mod catalog;
mod media;
mod publish;
mod setup;
mod sftp;
mod steam;
mod transcode;

use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, RwLock, RwLockReadGuard},
    time::{Duration, Instant},
};

use anyhow::{anyhow, ensure, Context, Result};
use argon2::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use base64::{engine::general_purpose::STANDARD_NO_PAD, Engine};
use chrono::{DateTime, Utc};
use fs2::FileExt;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;
use walkdir::WalkDir;
use wisp_common::{clean_tag, clean_tags, clean_title, valid_id, Format, Visibility};

use catalog::{Capture, Folder, GameIcon};
pub use media::Preview;
pub use publish::{Action, Progress};
pub use setup::{ConnectionCheck, GalleryCheck, PublisherKey};
pub use transcode::{Encoder, TranscodeOptions, VideoCodec};

pub struct Publisher {
    db: Mutex<Connection>,
    token: RwLock<Option<String>>,
    password_attempt: Mutex<Option<Instant>>,
    active: Mutex<HashSet<String>>,
    cache: PathBuf,
    icons: PathBuf,
    keys: PathBuf,
    thumbnails: Mutex<()>,
    scan: Mutex<()>,
    _instance: File,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SshSettings {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub key_path: String,
    pub fingerprint: String,
    pub public_url: String,
}

impl SshSettings {
    fn normalized(mut self) -> Result<Self> {
        self.host = self.host.trim().trim_start_matches('[').trim_end_matches(']').to_owned();
        self.user = self.user.trim().to_owned();
        self.fingerprint = self.fingerprint.trim().to_owned();
        let url = Url::parse(self.public_url.trim()).context("Enter your public gallery origin")?;
        ensure!(
            url.has_host() && url.username().is_empty() && url.password().is_none()
                && url.path() == "/" && url.query().is_none() && url.fragment().is_none(),
            "Use an origin such as https://clips.example.com without a path"
        );
        let local_host = match url.host() {
            Some(url::Host::Ipv4(address)) => address.is_private() || address.is_loopback(),
            Some(url::Host::Ipv6(address)) => address.is_loopback(),
            Some(url::Host::Domain("localhost")) => true,
            _ => false,
        };
        ensure!(
            url.scheme() == "https" || (url.scheme() == "http" && local_host),
            "Use HTTPS or an HTTP address on your local network"
        );
        self.public_url = url.origin().ascii_serialization();
        self.validate()?;
        Ok(self)
    }

    pub fn validate(&self) -> Result<()> {
        validate_address(&self.host, self.port)?;
        ensure!(
            !self.user.is_empty() && self.user.len() <= 64
                && self.user.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.')),
            "Enter the dedicated SFTP account name"
        );
        let hash = self.fingerprint.strip_prefix("SHA256:").and_then(|data| STANDARD_NO_PAD.decode(data).ok());
        ensure!(hash.is_some_and(|hash| hash.len() == 32), "Enter the server's SHA256 SSH fingerprint");
        ensure!(Path::new(&self.key_path).is_absolute(), "Choose the publisher's SSH private key");
        Ok(())
    }
}

fn validate_address(host: &str, port: u16) -> Result<()> {
    ensure!(
        port > 0 && !host.is_empty() && host.len() <= 253
            && (host.parse::<std::net::IpAddr>().is_ok()
                || host.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))),
        "Enter the hosting computer's LAN IP or hostname and its SFTP port"
    );
    Ok(())
}

#[derive(Serialize)]
pub struct OwnerStatus {
    pub initialized: bool,
    pub unlocked: bool,
}

#[derive(Serialize)]
pub struct Snapshot {
    pub token: String,
    pub items: Vec<CaptureView>,
    pub folders: Vec<Folder>,
    pub game_icons: Vec<GameIcon>,
    pub host: Option<SshSettings>,
}

#[derive(Default, Serialize)]
pub struct IconSearch {
    pub found: u32,
    /// Why the search stopped early, such as Steam being unreachable.
    pub problem: Option<String>,
}

#[derive(Serialize)]
pub struct CaptureView {
    id: String,
    filename: String,
    title: String,
    tags: Vec<String>,
    extra_tags: Vec<String>,
    game: Option<String>,
    game_override: Option<String>,
    game_hint: Option<String>,
    hint_source: Option<&'static str>,
    captured_at: DateTime<Utc>,
    video: bool,
    trashed: bool,
    visible: Option<Visibility>,
    link: Option<String>,
    pending: Option<Action>,
    error: Option<String>,
    needs_cleanup: bool,
    cleanup_error: Option<String>,
}

#[derive(Deserialize)]
pub struct Edit {
    pub title: String,
    pub game: String,
    pub tags: Vec<String>,
}

#[derive(Default, Serialize)]
pub struct ScanResult {
    pub discovered: usize,
    pub skipped: usize,
    pub unavailable_folders: usize,
}

#[derive(Serialize)]
pub struct Details {
    pub video: bool,
    pub hdr: bool,
    pub duration_seconds: f64,
}

pub fn new_id() -> String { Uuid::new_v4().simple().to_string() }

impl Publisher {
    pub fn open(data: &Path) -> Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
            fs::DirBuilder::new().recursive(true).mode(0o700).create(data)?;
            fs::set_permissions(data, fs::Permissions::from_mode(0o700))?;
        }
        #[cfg(not(unix))]
        fs::create_dir_all(data)?;

        let instance = OpenOptions::new().create(true).truncate(false).read(true).write(true)
            .open(data.join("publisher.lock"))?;
        FileExt::try_lock_exclusive(&instance).context("Wisp is already running for this profile")?;
        let db = Connection::open(data.join("catalog.sqlite3"))?;
        catalog::init(&db)?;
        let cache = data.join("thumbnails");
        fs::create_dir_all(&cache)?;
        Ok(Self {
            db: Mutex::new(db),
            token: RwLock::new(None),
            password_attempt: Mutex::new(None),
            active: Mutex::new(HashSet::new()),
            cache,
            icons: data.join("game-icons"),
            keys: data.join("keys"),
            thumbnails: Mutex::new(()),
            scan: Mutex::new(()),
            _instance: instance,
        })
    }

    pub fn status(&self) -> Result<OwnerStatus> {
        let unlocked = self.token.read().map_err(|_| anyhow!("Owner lock unavailable"))?.is_some();
        let initialized = catalog::setting(&*self.db()?, "owner")?.is_some();
        Ok(OwnerStatus { initialized, unlocked })
    }

    pub fn create_owner(&self, password: &str) -> Result<()> {
        ensure!(password.chars().count() >= 12 && password.len() <= 1024, "Use a password with at least 12 characters");
        let mut token = self.token.write().map_err(|_| anyhow!("Owner lock unavailable"))?;
        let db = self.db()?;
        ensure!(catalog::setting(&db, "owner")?.is_none(), "This profile already has an owner");
        let salt = SaltString::encode_b64(Uuid::new_v4().as_bytes()).map_err(|_| anyhow!("Could not create an owner salt"))?;
        let hash = Argon2::default().hash_password(password.as_bytes(), &salt)
            .map_err(|_| anyhow!("Could not protect the owner password"))?.to_string();
        catalog::set_setting(&db, "owner", &hash)?;
        *token = Some(new_id());
        Ok(())
    }

    pub fn unlock(&self, password: &str) -> Result<()> {
        ensure!(password.len() <= 1024, "Incorrect password");
        let mut attempt = self.password_attempt.lock().map_err(|_| anyhow!("Owner lock unavailable"))?;
        ensure!(!attempt.is_some_and(|time| time.elapsed() < Duration::from_secs(1)), "Wait a moment before trying again");
        *attempt = Some(Instant::now());
        let hash = catalog::setting(&*self.db()?, "owner")?.context("Create the owner account first")?;
        let hash = PasswordHash::new(&hash).map_err(|_| anyhow!("The stored owner password hash is unreadable"))?;
        Argon2::default().verify_password(password.as_bytes(), &hash).map_err(|_| anyhow!("Incorrect password"))?;
        let mut token = self.token.write().map_err(|_| anyhow!("Owner lock unavailable"))?;
        *token = Some(new_id());
        *attempt = None;
        Ok(())
    }

    pub fn lock(&self) -> Result<()> {
        let mut token = self.token.write().map_err(|_| anyhow!("Owner lock unavailable"))?;
        *token = None;
        Ok(())
    }

    pub fn owner_token(&self) -> Result<String> {
        self.require()?.as_ref().cloned().context("Unlock Wisp first")
    }

    pub fn snapshot(&self) -> Result<Snapshot> {
        let owner = self.require()?;
        let db = self.db()?;
        let folders = catalog::folders(&db)?;
        let game_icons = catalog::game_icons(&db)?;
        let host = catalog::connection(&db)?;
        let mut items = Vec::new();
        for item in catalog::all(&db)? {
            let (hint, hint_source) = catalog::game_hint(&item, &folders);
            let live = item.publication.live.as_ref();
            let tags = self.effective_tags(&item, &folders)?;
            items.push(CaptureView {
                id: item.id,
                filename: item.path.file_name().and_then(|name| name.to_str()).unwrap_or("Capture").to_owned(),
                title: item.title,
                tags,
                extra_tags: item.tags,
                game: item.game_override.clone().or_else(|| hint.clone()),
                game_override: item.game_override,
                game_hint: hint,
                hint_source,
                captured_at: item.captured_at,
                video: Format::from_path(&item.path).is_some_and(Format::is_video),
                trashed: item.trashed,
                visible: live.map(|live| live.manifest.visibility),
                link: live.map(|live| format!("{}/watch/{}", live.host.public_url, live.manifest.share_id)),
                pending: item.publication.pending.as_ref().map(|job| job.action),
                error: item.publication.error.clone(),
                needs_cleanup: !item.publication.cleanup.is_empty(),
                cleanup_error: item.publication.cleanup.iter().find_map(|entry| entry.error.clone()),
            });
        }
        Ok(Snapshot { token: owner.as_ref().cloned().context("Unlock Wisp first")?, items, folders, game_icons, host })
    }

    pub fn add_files(&self, token: &str, files: Vec<PathBuf>) -> Result<ScanResult> {
        let _owner = self.require_token(token)?;
        let mut result = ScanResult::default();
        let mut db = self.db()?;
        let tx = db.transaction()?;
        for path in files {
            match catalog::insert(&tx, &path, true) {
                Ok(()) => result.discovered += 1,
                Err(_) => result.skipped += 1,
            }
        }
        tx.commit()?;
        Ok(result)
    }

    pub fn add_folder(&self, token: &str, folder: PathBuf) -> Result<()> {
        let _owner = self.require_token(token)?;
        catalog::add_folder(&*self.db()?, folder)
    }

    pub fn set_folder_game(&self, id: &str, game: &str) -> Result<()> {
        let _owner = self.require()?;
        let game = optional_tag(game)?;
        catalog::folder_rule(&*self.db()?, id, game.as_deref())
    }

    pub fn remove_folder(&self, id: &str) -> Result<()> {
        let _owner = self.require()?;
        catalog::remove_folder(&*self.db()?, id)
    }

    pub fn scan(&self) -> Result<ScanResult> {
        let token = self.owner_token()?;
        let Ok(_scan) = self.scan.try_lock() else { return Ok(ScanResult::default()) };
        let folders = catalog::folders(&*self.db()?)?;
        let mut result = ScanResult::default();
        let mut paths = HashSet::new();
        for folder in &folders {
            let root = Path::new(&folder.path);
            if dunce::canonicalize(root).ok().as_deref() != Some(root) || !root.is_dir() {
                result.unavailable_folders += 1;
                continue;
            }
            for entry in WalkDir::new(root).follow_links(false).follow_root_links(false) {
                match entry {
                    Ok(entry) if entry.file_type().is_file() && Format::from_path(entry.path()).is_some() => {
                        paths.insert(entry.into_path());
                    }
                    Err(_) => result.skipped += 1,
                    _ => {}
                }
            }
        }
        let _owner = self.require_token(&token)?;
        let mut db = self.db()?;
        let current = catalog::folders(&db)?;
        let existing: HashSet<_> = catalog::all(&db)?.into_iter().map(|item| item.path).collect();
        let tx = db.transaction()?;
        for path in paths.difference(&existing) {
            if !current.iter().any(|folder| path.starts_with(Path::new(&folder.path))) {
                continue;
            }
            match catalog::insert(&tx, path, false) {
                Ok(()) => result.discovered += 1,
                Err(_) => result.skipped += 1,
            }
        }
        tx.commit()?;
        Ok(result)
    }

    pub fn edit(&self, id: &str, edit: Edit) -> Result<()> {
        let _owner = self.require()?;
        let title = clean_title(&edit.title)?;
        let game = optional_tag(&edit.game)?;
        let tags = clean_tags(&edit.tags)?;
        ensure!(tags.len() <= 11, "Use at most 11 additional tags");
        catalog::edit(&*self.db()?, id, &title, &tags, game.as_deref())
    }

    pub fn trash(&self, id: &str, trashed: bool) -> Result<()> {
        let _owner = self.require()?;
        catalog::set_trashed(&*self.db()?, id, trashed)
    }

    pub fn save_settings(&self, settings: SshSettings) -> Result<()> {
        let _owner = self.require()?;
        let settings = settings.normalized()?;
        ensure!(Path::new(&settings.key_path).is_file(), "Choose a readable SSH private key file");
        catalog::set_setting(&*self.db()?, "host", &serde_json::to_string(&settings)?)
    }

    /// Replaces a game's icon with a square copy of the chosen image.
    pub fn set_game_icon(&self, token: &str, game: &str, source: &Path) -> Result<()> {
        drop(self.require_token(token)?);
        let key = clean_tag(game)?.to_lowercase();
        let staged = setup::convert_icon(source, &self.icons)?;
        self.store_icon(token, &key, &staged, true).map(drop)
    }

    /// Moves a converted icon into place. Without `replace`, a game that got or lost an icon meanwhile keeps that choice.
    fn store_icon(&self, token: &str, key: &str, staged: &Path, replace: bool) -> Result<bool> {
        let id = new_id();
        let icon = self.icons.join(format!("{id}.png"));
        let result = (|| {
            let _owner = self.require_token(token)?;
            let db = self.db()?;
            if !replace && catalog::icon_settled(&db, key)? {
                return Ok(false);
            }
            fs::rename(staged, &icon).context("Save the game icon")?;
            match catalog::replace_game_icon(&db, key, Some(&id)) {
                Ok(previous) => {
                    if let Some(previous) = previous {
                        let _ = fs::remove_file(self.icons.join(format!("{previous}.png")));
                    }
                    Ok(true)
                }
                Err(error) => {
                    let _ = fs::remove_file(&icon);
                    Err(error)
                }
            }
        })();
        // Nothing is left to remove after a successful move.
        let _ = fs::remove_file(staged);
        result
    }

    pub fn remove_game_icon(&self, game: &str) -> Result<()> {
        let _owner = self.require()?;
        let key = clean_tag(game)?.to_lowercase();
        let db = self.db()?;
        // Remembered, so Wisp doesn't put a Steam icon back.
        catalog::settle_icon(&db, &key)?;
        if let Some(previous) = catalog::replace_game_icon(&db, &key, None)? {
            let _ = fs::remove_file(self.icons.join(format!("{previous}.png")));
        }
        Ok(())
    }

    /// Looks up a Steam icon for every game that has none and hasn't been looked up before.
    pub fn find_game_icons(&self) -> Result<IconSearch> {
        self.find_game_icons_with(&steam::download)
    }

    fn find_game_icons_with(&self, fetch: steam::Fetch) -> Result<IconSearch> {
        let token = self.owner_token()?;
        let mut search = IconSearch::default();
        for game in self.games_to_look_up(&token)? {
            match self.look_up_icon(&token, &game, false, fetch) {
                Ok(true) => search.found += 1,
                Ok(false) => {}
                Err(error) => {
                    // Steam is probably unreachable, so the remaining games wait for next time.
                    search.problem = Some(format!("{error:#}"));
                    break;
                }
            }
        }
        Ok(search)
    }

    /// Looks up one game's icon on Steam, replacing any current one. Returns false when Steam has no match.
    pub fn find_game_icon(&self, game: &str) -> Result<bool> {
        let token = self.owner_token()?;
        self.look_up_icon(&token, game, true, &steam::download)
    }

    fn look_up_icon(&self, token: &str, game: &str, replace: bool, fetch: steam::Fetch) -> Result<bool> {
        let name = clean_tag(game)?;
        let key = name.to_lowercase();
        let staged = match steam::find_icon(&name, fetch)? {
            Some(address) => {
                let image = fetch(&address)?;
                fs::create_dir_all(&self.icons).context("Create the game icon folder")?;
                let download = self.icons.join(format!(".{}.download", new_id()));
                fs::write(&download, image).context("Save the downloaded icon")?;
                let staged = setup::convert_icon(&download, &self.icons);
                let _ = fs::remove_file(&download);
                Some(staged?)
            }
            None => None,
        };
        let stored = match staged {
            Some(staged) => self.store_icon(token, &key, &staged, replace)?,
            None => false,
        };
        let _owner = self.require_token(token)?;
        catalog::settle_icon(&*self.db()?, &key)?;
        Ok(stored)
    }

    /// Games on captures outside the Trash that have no icon and haven't been looked up.
    fn games_to_look_up(&self, token: &str) -> Result<Vec<String>> {
        let _owner = self.require_token(token)?;
        let db = self.db()?;
        let folders = catalog::folders(&db)?;
        let mut games = BTreeMap::new();
        for item in catalog::all(&db)?.into_iter().filter(|item| !item.trashed) {
            let hint = catalog::game_hint(&item, &folders).0;
            let Some(name) = item.game_override.or(hint).and_then(|game| clean_tag(&game).ok()) else { continue };
            let key = name.to_lowercase();
            if !games.contains_key(&key) && !catalog::icon_settled(&db, &key)? {
                games.insert(key, name);
            }
        }
        Ok(games.into_values().collect())
    }

    pub fn icon_preview(&self, token: &str, id: &str, range: Option<&str>, head: bool) -> Result<Preview> {
        let _owner = self.require_token(token)?;
        ensure!(valid_id(id), "Invalid icon ID");
        ensure!(catalog::has_game_icon(&*self.db()?, id)?, "The game icon was not found");
        let file = File::open(self.icons.join(format!("{id}.png"))).context("Open the game icon")?;
        ensure!(file.metadata()?.is_file(), "The game icon was not found");
        media::response(file, "image/png", range, head)
    }

    /// Creates Wisp's own publisher key on first use and returns its public half.
    pub fn create_publisher_key(&self) -> Result<PublisherKey> {
        let token = self.owner_token()?;
        let key = setup::create_key(&self.keys)?;
        drop(self.require_token(&token)?);
        Ok(key)
    }

    pub fn publisher_public_key(&self, private_key: &Path) -> Result<String> {
        let token = self.owner_token()?;
        let public_key = setup::public_key(private_key)?;
        drop(self.require_token(&token)?);
        Ok(public_key)
    }

    /// Reads a host's SSH fingerprint so the owner can compare it with the one the host shows.
    pub fn probe_fingerprint(&self, host: &str, port: u16) -> Result<String> {
        let token = self.owner_token()?;
        let host = host.trim().trim_start_matches('[').trim_end_matches(']');
        validate_address(host, port)?;
        let fingerprint = sftp::fingerprint(host, port)?;
        drop(self.require_token(&token)?);
        Ok(fingerprint)
    }

    /// Logs in with unsaved settings, checks the upload folders and asks the gallery whether it is running.
    pub fn test_connection(&self, settings: SshSettings) -> Result<ConnectionCheck> {
        let token = self.owner_token()?;
        let settings = settings.normalized()?;
        ensure!(Path::new(&settings.key_path).is_file(), "Choose a readable SSH private key file");
        let mut connection = sftp::Sftp::connect(&settings)?;
        publish::check_roots(&mut connection)?;
        drop(connection);
        let gallery = setup::check_gallery(&settings.public_url);
        drop(self.require_token(&token)?);
        Ok(ConnectionCheck { gallery })
    }

    pub fn inspect(&self, id: &str) -> Result<Details> {
        let token = self.owner_token()?;
        let path = self.source_path(id)?;
        let source = media::Source::open(&path, false)?;
        let _owner = self.require_token(&token)?;
        Ok(Details {
            video: source.format.is_video(),
            hdr: source.video.as_ref().is_some_and(transcode::VideoInfo::is_hdr),
            duration_seconds: source.duration_seconds,
        })
    }

    pub fn transcode_to(
        &self,
        id: &str,
        destination: &Path,
        options: &TranscodeOptions,
        mut progress: impl FnMut(f64),
    ) -> Result<String> {
        let activity = self.start_activity(id)?;
        let path = self.source_path(id)?;
        let source = media::Source::open(&path, true)?;
        let video = source.video.as_ref().context("Choose a video to transcode")?;
        let extension = options.codec.extension();
        ensure!(
            destination.extension().and_then(|value| value.to_str()).is_some_and(|value| value.eq_ignore_ascii_case(extension)),
            "Save the encoded copy as a .{extension} file"
        );
        ensure!(!destination.exists(), "Choose a new file name for the encoded copy");
        let parent = destination.parent().filter(|path| path.is_dir()).context("Choose a destination folder")?;
        let trial = tempfile::tempdir_in(parent).context("Create a temporary folder for encoding")?;
        let output = trial.path().join(format!("video.{extension}"));
        let encoder = transcode::encode(&path, &output, video, options, |seconds| {
            progress((seconds / source.duration_seconds).clamp(0.0, 1.0));
        })?;
        source.check_unchanged(&path)?;
        let _owner = self.require_token(&activity.token)?;
        tempfile::TempPath::try_from_path(output)?
            .persist_noclobber(destination)
            .context("Save the new encoded copy")?;
        Ok(encoder)
    }

    pub fn preview(&self, token: &str, id: &str, thumbnail: bool, range: Option<&str>, head: bool) -> Result<Preview> {
        let (file, mime) = if thumbnail {
            drop(self.require_token(token)?);
            let path = self.source_path(id)?;
            let source = media::Source::open(&path, false)?;
            (self.open_thumbnail(&source, id, &path)?, "image/jpeg")
        } else {
            self.open_preview_media(token, id)?
        };
        let response = media::response(file, mime, range, head)?;
        let _owner = self.require_token(token)?;
        Ok(response)
    }

    pub fn open_preview_media(&self, token: &str, id: &str) -> Result<(File, &'static str)> {
        let _owner = self.require_token(token)?;
        let path = self.source_path(id)?;
        let format = Format::from_path(&path).context("Unsupported media format")?;
        let file = File::open(path)?;
        ensure!(file.metadata()?.is_file(), "The source is unavailable");
        Ok((file, format.content_type()))
    }

    pub fn confirmed_link(&self, id: &str) -> Result<String> {
        let _owner = self.require()?;
        let item = catalog::get(&*self.db()?, id)?;
        ensure!(item.publication.pending.is_none(), "Wait for the hosting change to be confirmed before copying");
        let live = item.publication.live.context("This capture is private")?;
        Ok(format!("{}/watch/{}", live.host.public_url, live.manifest.share_id))
    }

    fn source_path(&self, id: &str) -> Result<PathBuf> {
        ensure!(valid_id(id), "Invalid capture ID");
        let db = self.db()?;
        let item = catalog::get(&db, id)?;
        catalog::approved(&item, &catalog::folders(&db)?)
    }

    fn effective_tags(&self, item: &Capture, folders: &[Folder]) -> Result<Vec<String>> {
        let hint = catalog::game_hint(item, folders).0;
        let game = item.game_override.clone().or(hint);
        let tags: Vec<_> = game.into_iter().chain(item.tags.iter().cloned()).collect();
        clean_tags(&tags)
    }

    fn open_thumbnail(&self, source: &media::Source, id: &str, path: &Path) -> Result<File> {
        ensure!(valid_id(id), "Invalid capture ID");
        let _single_generator = self.thumbnails.lock().map_err(|_| anyhow!("Thumbnail generation unavailable"))?;
        File::open(source.thumbnail(&self.cache, id, path)?).context("Open the generated thumbnail")
    }

    fn start_activity(&self, id: &str) -> Result<Activity<'_>> {
        let owner = self.require()?;
        let token = owner.as_ref().cloned().context("Unlock Wisp first")?;
        ensure!(valid_id(id), "Invalid capture ID");
        let mut active = self.active.lock().map_err(|_| anyhow!("Publisher activity lock unavailable"))?;
        ensure!(active.insert(id.to_owned()), "Another operation is already running for this capture");
        Ok(Activity { owner: self, id: id.to_owned(), token })
    }

    fn require(&self) -> Result<RwLockReadGuard<'_, Option<String>>> {
        let owner = self.token.read().map_err(|_| anyhow!("Owner lock unavailable"))?;
        ensure!(owner.is_some(), "Unlock Wisp first");
        Ok(owner)
    }

    fn require_token(&self, token: &str) -> Result<RwLockReadGuard<'_, Option<String>>> {
        let owner = self.require()?;
        ensure!(owner.as_deref() == Some(token), "Unlock Wisp again");
        Ok(owner)
    }

    fn db(&self) -> Result<MutexGuard<'_, Connection>> {
        self.db.lock().map_err(|_| anyhow!("Publisher catalog unavailable"))
    }
}

fn optional_tag(value: &str) -> Result<Option<String>> {
    if value.trim().is_empty() { Ok(None) } else { clean_tag(value).map(Some) }
}

struct Activity<'a> {
    owner: &'a Publisher,
    id: String,
    token: String,
}

impl Drop for Activity<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.owner.active.lock() {
            active.remove(&self.id);
        }
    }
}

#[cfg(test)]
mod tests;
