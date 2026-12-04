use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use anyhow::{anyhow, ensure, Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use wisp_common::{clean_title, Format};

use crate::{new_id, publish::Publication, SshSettings};

#[derive(Clone)]
pub struct Capture {
    pub id: String,
    pub path: PathBuf,
    pub explicit: bool,
    pub captured_at: DateTime<Utc>,
    pub title: String,
    pub tags: Vec<String>,
    pub game_override: Option<String>,
    pub trashed: bool,
    pub publication: Publication,
}

#[derive(Clone, Serialize)]
pub struct Folder {
    pub id: String,
    pub path: String,
    pub game: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct GameIcon {
    pub game: String,
    pub id: String,
}

pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = FULL;
         CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS folders (
             id TEXT PRIMARY KEY,
             path TEXT UNIQUE NOT NULL,
             game TEXT
         );
         CREATE TABLE IF NOT EXISTS captures (
             id TEXT PRIMARY KEY,
             path TEXT UNIQUE NOT NULL,
             explicit INTEGER NOT NULL,
             captured_at TEXT NOT NULL,
             title TEXT NOT NULL,
             tags TEXT NOT NULL DEFAULT '[]',
             game_override TEXT,
             trashed INTEGER NOT NULL DEFAULT 0,
             publication TEXT NOT NULL DEFAULT '{}'
         );
         CREATE TABLE IF NOT EXISTS game_icons (
             game TEXT PRIMARY KEY,
             id TEXT UNIQUE NOT NULL
         );
         CREATE TABLE IF NOT EXISTS icon_lookups (game TEXT PRIMARY KEY);",
    )?;
    Ok(())
}

pub fn setting(db: &Connection, key: &str) -> Result<Option<String>> {
    Ok(db.query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| row.get(0)).optional()?)
}

pub fn set_setting(db: &Connection, key: &str, value: &str) -> Result<()> {
    db.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub fn connection(db: &Connection) -> Result<Option<SshSettings>> {
    setting(db, "host")?.map(|raw| serde_json::from_str(&raw).map_err(Into::into)).transpose()
}

pub fn folders(db: &Connection) -> Result<Vec<Folder>> {
    let mut query = db.prepare("SELECT id, path, game FROM folders ORDER BY length(path) DESC, path")?;
    let folders = query.query_map([], |row| Ok(Folder { id: row.get(0)?, path: row.get(1)?, game: row.get(2)? }))?;
    Ok(folders.collect::<rusqlite::Result<_>>()?)
}

pub fn add_folder(db: &Connection, path: PathBuf) -> Result<()> {
    let path = dunce::canonicalize(path).context("Open the selected folder")?;
    ensure!(path.is_dir(), "Choose a capture folder");
    db.execute(
        "INSERT OR IGNORE INTO folders (id, path) VALUES (?1, ?2)",
        params![new_id(), path_text(&path)?],
    )?;
    Ok(())
}

pub fn folder_rule(db: &Connection, id: &str, game: Option<&str>) -> Result<()> {
    ensure!(db.execute("UPDATE folders SET game = ?2 WHERE id = ?1", params![id, game])? == 1, "Folder was removed");
    Ok(())
}

pub fn remove_folder(db: &Connection, id: &str) -> Result<()> {
    db.execute("DELETE FROM folders WHERE id = ?1", [id])?;
    Ok(())
}

pub fn game_icons(db: &Connection) -> Result<Vec<GameIcon>> {
    let mut query = db.prepare("SELECT game, id FROM game_icons ORDER BY game")?;
    let icons = query.query_map([], |row| Ok(GameIcon { game: row.get(0)?, id: row.get(1)? }))?;
    Ok(icons.collect::<rusqlite::Result<_>>()?)
}

/// Sets or clears the icon for a lowercase game key and returns the replaced icon ID.
pub fn replace_game_icon(db: &Connection, game: &str, id: Option<&str>) -> Result<Option<String>> {
    let previous = db.query_row("SELECT id FROM game_icons WHERE game = ?1", [game], |row| row.get(0)).optional()?;
    match id {
        Some(id) => db.execute(
            "INSERT INTO game_icons (game, id) VALUES (?1, ?2) ON CONFLICT(game) DO UPDATE SET id = excluded.id",
            params![game, id],
        )?,
        None => db.execute("DELETE FROM game_icons WHERE game = ?1", [game])?,
    };
    Ok(previous)
}

/// Whether a game has an icon, or Wisp shouldn't look for one by itself.
pub fn icon_settled(db: &Connection, game: &str) -> Result<bool> {
    let query = "SELECT 1 FROM game_icons WHERE game = ?1 UNION ALL SELECT 1 FROM icon_lookups WHERE game = ?1";
    Ok(db.query_row(query, [game], |_| Ok(())).optional()?.is_some())
}

/// Remembers that a game was looked up, or that its icon was removed.
pub fn settle_icon(db: &Connection, game: &str) -> Result<()> {
    db.execute("INSERT OR IGNORE INTO icon_lookups (game) VALUES (?1)", [game])?;
    Ok(())
}

pub fn has_game_icon(db: &Connection, id: &str) -> Result<bool> {
    Ok(db.query_row("SELECT 1 FROM game_icons WHERE id = ?1", [id], |_| Ok(())).optional()?.is_some())
}

pub fn insert(db: &Connection, path: &Path, explicit: bool) -> Result<()> {
    let format = Format::from_path(path).context("Choose JPEG, PNG, WebP, or an H.264 MP4")?;
    let path = dunce::canonicalize(path).context("Open the selected capture")?;
    ensure!(Format::from_path(&path) == Some(format), "The capture extension and file target disagree");
    let info = fs::metadata(&path)?;
    ensure!(info.is_file(), "Choose a regular media file");
    let captured_at: DateTime<Utc> = info.modified().unwrap_or(SystemTime::now()).into();
    let title = default_title(&path);
    db.execute(
        "INSERT INTO captures (id, path, explicit, captured_at, title) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(path) DO UPDATE SET explicit = captures.explicit OR excluded.explicit",
        params![new_id(), path_text(&path)?, explicit, captured_at.to_rfc3339(), title],
    )?;
    Ok(())
}

pub fn all(db: &Connection) -> Result<Vec<Capture>> {
    let mut query = db.prepare(
        "SELECT id, path, explicit, captured_at, title, tags, game_override, trashed, publication
         FROM captures ORDER BY captured_at DESC, id",
    )?;
    let rows = query.query_map([], decode)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get(db: &Connection, id: &str) -> Result<Capture> {
    db.query_row(
        "SELECT id, path, explicit, captured_at, title, tags, game_override, trashed, publication
         FROM captures WHERE id = ?1", [id], decode,
    ).optional()?.ok_or_else(|| anyhow!("Capture was not found"))
}

fn decode(row: &Row<'_>) -> rusqlite::Result<Capture> {
    fn parse_error(column: usize, error: impl std::error::Error + Send + Sync + 'static) -> rusqlite::Error {
        rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, Box::new(error))
    }
    let date: String = row.get(3)?;
    let tags: String = row.get(5)?;
    let publication: String = row.get(8)?;
    Ok(Capture {
        id: row.get(0)?,
        path: PathBuf::from(row.get::<_, String>(1)?),
        explicit: row.get(2)?,
        captured_at: DateTime::parse_from_rfc3339(&date).map_err(|error| parse_error(3, error))?.with_timezone(&Utc),
        title: row.get(4)?,
        tags: serde_json::from_str(&tags).map_err(|error| parse_error(5, error))?,
        game_override: row.get(6)?,
        trashed: row.get(7)?,
        publication: serde_json::from_str(&publication).map_err(|error| parse_error(8, error))?,
    })
}

pub fn edit(db: &Connection, id: &str, title: &str, tags: &[String], game: Option<&str>) -> Result<()> {
    ensure!(
        db.execute(
            "UPDATE captures SET title = ?2, tags = ?3, game_override = ?4 WHERE id = ?1",
            params![id, title, serde_json::to_string(tags)?, game],
        )? == 1,
        "Capture was not found"
    );
    Ok(())
}

pub fn set_trashed(db: &Connection, id: &str, trash: bool) -> Result<()> {
    ensure!(db.execute("UPDATE captures SET trashed = ?2 WHERE id = ?1", params![id, trash])? == 1, "Capture was not found");
    Ok(())
}

pub fn save_publication(db: &Connection, id: &str, state: &Publication) -> Result<()> {
    ensure!(db.execute("UPDATE captures SET publication = ?2 WHERE id = ?1", params![id, serde_json::to_string(state)?])? == 1, "Capture was not found");
    Ok(())
}

fn path_text(path: &Path) -> Result<&str> {
    path.to_str().context("The selected path is not valid Unicode")
}

const GAMES: &[(&str, &str)] = &[
    ("abioticfactor", "Abiotic Factor"),
    ("bf6", "Battlefield 6"),
    ("btd6", "Bloons TD 6"),
    ("cs2", "Counter-Strike 2"),
    ("farmingsimulator", "Farming Simulator"),
    ("fortnite", "Fortnite"),
    ("gmod", "Garry's Mod"),
    ("hll", "Hell Let Loose"),
    ("intruder", "Intruder"),
    ("minecraft", "Minecraft"),
    ("mw3", "Modern Warfare III"),
    ("peak", "PEAK"),
    ("portal2", "Portal 2"),
    ("roblox", "Roblox"),
    ("rust", "Rust"),
    ("tarkov", "Escape from Tarkov"),
    ("tarkovarena", "Tarkov Arena"),
    ("thefinals", "THE FINALS"),
    ("thefirstdescendant", "The First Descendant"),
];

fn name_parts(path: &Path) -> (&str, Option<&'static str>) {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Capture");
    if let Some((prefix, title)) = stem.split_once('_') {
        if let Some((_, name)) = GAMES.iter().find(|(code, _)| code.eq_ignore_ascii_case(prefix)) {
            return (if title.is_empty() { stem } else { title }, Some(*name));
        }
    }
    (stem, None)
}

fn default_title(path: &Path) -> String {
    let raw = name_parts(path).0.replace('_', " ");
    let title: String = raw.chars().filter(|char| !char.is_control()).take(160).collect();
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = title.chars();
    let Some(first) = chars.next() else { return "Capture".into() };
    let title: String = first.to_uppercase().chain(chars).take(160).collect();
    clean_title(&title).unwrap_or_else(|_| "Capture".into())
}

pub fn game_hint(capture: &Capture, folders: &[Folder]) -> (Option<String>, Option<&'static str>) {
    if let Some(game) = folders.iter()
        .filter(|folder| capture.path.starts_with(Path::new(&folder.path)))
        .find_map(|folder| folder.game.clone())
    {
        return (Some(game), Some("folder"));
    }
    match name_parts(&capture.path).1 {
        Some(name) => (Some(name.into()), Some("filename")),
        None => (None, None),
    }
}

pub fn approved(capture: &Capture, folders: &[Folder]) -> Result<PathBuf> {
    let path = dunce::canonicalize(&capture.path).context("The source capture is missing or inaccessible")?;
    ensure!(path == capture.path, "The source path has moved. Add the new file through the picker");
    ensure!(
        capture.explicit || folders.iter().any(|folder| path.starts_with(Path::new(&folder.path))),
        "Add this capture or its folder again to preview the source"
    );
    Ok(path)
}
