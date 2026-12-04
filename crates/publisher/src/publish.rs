use std::{fs::File, io::Cursor, path::PathBuf};

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use wisp_common::{valid_id, Format, Manifest, Rendition, Visibility, MANIFEST, MAX_MANIFEST, POSTER, RENDITION_SCHEMA_VERSION, SCHEMA_VERSION};

use crate::{catalog, media::Source, new_id, sftp::Sftp, transcode, Encoder, Publisher, SshSettings, TranscodeOptions, VideoCodec};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Publication {
    pub share_id: Option<String>,
    pub live: Option<Live>,
    pub pending: Option<Job>,
    pub error: Option<String>,
    pub cleanup: Vec<Cleanup>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Live {
    pub manifest: Manifest,
    pub host: SshSettings,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Publish,
    Update,
    Unpublish,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub action: Action,
    pub host: SshSettings,
    pub desired: Manifest,
    #[serde(default)]
    pub rendition_encoder: Option<Encoder>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Cleanup {
    id: String,
    host: SshSettings,
    format: Format,
    #[serde(default)]
    renditions: Vec<Rendition>,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Serialize)]
pub struct Progress {
    pub phase: &'static str,
    pub bytes: u64,
    pub total: u64,
}

impl Progress {
    fn phase(phase: &'static str) -> Self { Self { phase, bytes: 0, total: 0 } }
}

impl Publisher {
    pub fn publish(
        &self,
        id: &str,
        visibility: Visibility,
        report: impl FnMut(Progress),
    ) -> Result<()> {
        self.publish_with_renditions(id, visibility, None, report)
    }

    pub fn publish_with_renditions(
        &self,
        id: &str,
        visibility: Visibility,
        rendition_encoder: Option<Encoder>,
        report: impl FnMut(Progress),
    ) -> Result<()> {
        self.run_with_renditions(id, Some(visibility), false, rendition_encoder, Sftp::connect, report)
    }

    pub fn unpublish(&self, id: &str, report: impl FnMut(Progress)) -> Result<()> {
        self.run(id, None, false, Sftp::connect, report)
    }

    pub fn retry(&self, id: &str, report: impl FnMut(Progress)) -> Result<()> {
        self.run(id, None, true, Sftp::connect, report)
    }

    pub fn retry_cleanup(&self, id: &str) -> Result<()> {
        let _activity = self.start_activity(id)?;
        let entries = catalog::get(&*self.db()?, id)?.publication.cleanup;
        for entry in &entries {
            let result = Sftp::connect(&entry.host).and_then(|mut sftp| remove_stage(&mut sftp, &entry.id, entry.format, &entry.renditions));
            self.store_cleanup_result(id, entry, &result)?;
        }
        Ok(())
    }

    pub(super) fn run(
        &self,
        id: &str,
        visibility: Option<Visibility>,
        retry: bool,
        connect: impl FnMut(&SshSettings) -> Result<Sftp>,
        report: impl FnMut(Progress),
    ) -> Result<()> {
        self.run_with_renditions(id, visibility, retry, None, connect, report)
    }

    pub(super) fn run_with_renditions(
        &self,
        id: &str,
        visibility: Option<Visibility>,
        retry: bool,
        rendition_encoder: Option<Encoder>,
        mut connect: impl FnMut(&SshSettings) -> Result<Sftp>,
        mut report: impl FnMut(Progress),
    ) -> Result<()> {
        let activity = self.start_activity(id)?;
        report(Progress::phase("checking"));
        let item = catalog::get(&*self.db()?, id)?;
        let mut state = item.publication.clone();
        let mut source = None;
        let job = if retry {
            state.pending.clone().context("There is no pending upload or unpublish to retry")?
        } else {
            ensure!(state.pending.is_none(), "Retry the pending publication change first");
            let live = state.live.as_ref();
            let mut host = catalog::connection(&*self.db()?)?.context("Set up the gallery connection in Settings")?;
            // A new target is verified against the last confirmed manifest before any mutation.
            if let Some(live) = live {
                if live.host != host {
                    let mut proposed = connect(&host).context("Check the newly configured host for this capture")?;
                    require_commit(&mut proposed, &live.manifest).context(
                        "The new host is missing the confirmed publication. Copy the published directory or restore the previous connection settings",
                    )?;
                } else {
                    host = live.host.clone();
                }
            }

            let (action, desired) = match (visibility, live) {
                (None, Some(live)) => (Action::Unpublish, live.manifest.clone()),
                (None, None) => anyhow::bail!("This capture is already private"),
                (Some(visibility), live) => {
                    ensure!(!item.trashed, "Restore the capture before publishing");
                    let folders = catalog::folders(&*self.db()?)?;
                    let (format, renditions) = match live {
                        Some(live) => (live.manifest.format, live.manifest.renditions.clone()),
                        None => {
                            let path = catalog::approved(&item, &folders)?;
                            let checked = Source::open(&path, true)?;
                            let format = checked.format;
                            let renditions = match (&checked.video, rendition_encoder) {
                                (Some(video), Some(_)) => Rendition::lower_than(video.height),
                                _ => Vec::new(),
                            };
                            source = Some((path, checked));
                            (format, renditions)
                        }
                    };
                    let tags = self.effective_tags(&item, &folders)?;
                    let share_id = state.share_id.clone().unwrap_or_else(new_id);
                    let manifest = Manifest {
                        schema_version: live.map_or_else(|| {
                            if format == Format::Webm || !renditions.is_empty() { RENDITION_SCHEMA_VERSION } else { SCHEMA_VERSION }
                        }, |live| live.manifest.schema_version),
                        share_id,
                        revision: match live {
                            Some(live) => live.manifest.revision.checked_add(1).context("Publication revision limit reached")?,
                            None => 1,
                        },
                        kind: format.kind(),
                        format,
                        title: item.title,
                        tags,
                        captured_at: item.captured_at,
                        visibility,
                        renditions,
                    };
                    if let Some(live) = live {
                        if manifest.title == live.manifest.title
                            && manifest.tags == live.manifest.tags
                            && manifest.visibility == live.manifest.visibility
                        {
                            let _owner = self.require_token(&activity.token)?;
                            state.live = Some(Live { host, manifest: live.manifest.clone() });
                            catalog::save_publication(&*self.db()?, id, &state)?;
                            return Ok(());
                        }
                    }
                    (if live.is_some() { Action::Update } else { Action::Publish }, manifest)
                }
            };
            let job = Job { action, id: new_id(), desired, host, rendition_encoder };
            job.desired.validate(&job.desired.share_id)?;
            {
                let _owner = self.require_token(&activity.token)?;
                state.share_id = Some(job.desired.share_id.clone());
                state.pending = Some(job.clone());
                state.error = None;
                catalog::save_publication(&*self.db()?, id, &state)?;
            }
            job
        };

        let result = self.apply_remote(
            id, &job, state.live.as_ref(), source, &mut connect, &mut report,
        );
        if let Err(error) = &result {
            let mut current = catalog::get(&*self.db()?, id)?.publication;
            if current.pending.as_ref().is_some_and(|pending| pending.id == job.id) {
                current.error = Some(format!("{error:#}"));
                catalog::save_publication(&*self.db()?, id, &current)?;
            }
        }
        result
    }

    fn apply_remote(
        &self,
        id: &str,
        job: &Job,
        previous: Option<&Live>,
        mut source: Option<(PathBuf, Source)>,
        connect: &mut impl FnMut(&SshSettings) -> Result<Sftp>,
        report: &mut impl FnMut(Progress),
    ) -> Result<()> {
        ensure!(valid_id(&job.id), "Invalid pending operation ID");
        job.desired.validate(&job.desired.share_id)?;
        let live_path = format!("published/{}", job.desired.share_id);
        let staged_path = format!("staging/{}", job.id);

        let mut sftp = connect(&job.host)?;
        check_roots(&mut sftp)?;
        let observed = read_commit(&mut sftp, &job.desired.share_id)?;
        match job.action {
            Action::Publish => {
                if let Some(observed) = observed {
                    ensure!(observed == job.desired, "This share ID already has a different publication on the host");
                } else {
                    report(Progress::phase("preparing"));
                    if source.is_none() {
                        let db = self.db()?;
                        let item = catalog::get(&db, id)?;
                        let path = catalog::approved(&item, &catalog::folders(&db)?)?;
                        drop(db);
                        let prepared = Source::open(&path, true)?;
                        ensure!(prepared.format == job.desired.format, "The source format changed");
                        source = Some((path, prepared));
                    }
                    let (path, mut source) = source.context("Source capture is unavailable")?;
                    let working = (!job.desired.renditions.is_empty())
                        .then(|| tempfile::tempdir_in(&self.cache)).transpose()?;
                    let mut rendered = Vec::new();
                    let needs_upload = if let Some(working) = &working {
                        // Encoding can outlast an SSH session. Recheck the commit on a fresh channel.
                        drop(sftp);
                        let video = source.video.as_ref().context("This capture cannot have quality versions")?;
                        let count = job.desired.renditions.len() as u64;
                        for (index, rendition) in job.desired.renditions.iter().enumerate() {
                            ensure!(u32::from(rendition.height) < video.height, "The source size changed before encoding");
                            let name = rendition.file_name();
                            let destination = working.path().join(&name);
                            let options = TranscodeOptions {
                                codec: VideoCodec::H264,
                                encoder: job.rendition_encoder.unwrap_or(Encoder::Auto),
                                hdr_to_sdr: video.is_hdr(),
                                target_height: Some(rendition.height),
                                eight_bit: true,
                            };
                            let total = count * 100;
                            report(Progress { phase: "encoding", bytes: index as u64 * 100, total });
                            transcode::encode(&path, &destination, video, &options, |seconds| {
                                let percent = ((seconds / source.duration_seconds).clamp(0.0, 1.0) * 100.0) as u64;
                                report(Progress { phase: "encoding", bytes: index as u64 * 100 + percent, total });
                            }).with_context(|| format!("Encode the {}p quality", rendition.height))?;
                            rendered.push((name, File::open(destination)?));
                        }
                        source.check_unchanged(&path)?;
                        sftp = connect(&job.host)?;
                        check_roots(&mut sftp)?;
                        if let Some(observed) = read_commit(&mut sftp, &job.desired.share_id)? {
                            ensure!(observed == job.desired, "This share ID already has a different publication on the host");
                            false
                        } else {
                            true
                        }
                    } else {
                        true
                    };
                    if needs_upload {
                        let mut thumbnail = self.open_thumbnail(&source, id, &path)?;
                        let manifest = serde_json::to_vec(&job.desired)?;
                        let mut total = source.stamp.len() + thumbnail.metadata()?.len() + manifest.len() as u64;
                        for (_, rendition) in &rendered {
                            total += rendition.metadata()?.len();
                        }
                        remove_stage(&mut sftp, &job.id, job.desired.format, &job.desired.renditions)?;
                        sftp.mkdir(&staged_path)?;
                        let mut sent = 0;
                        let mut progress = |bytes| {
                            sent += bytes;
                            report(Progress { phase: "uploading", bytes: sent, total });
                        };
                        sftp.upload(
                            &format!("{staged_path}/{}", job.desired.format.file_name()),
                            &mut source.file, source.stamp.len(), &mut progress,
                        )?;
                        for (name, mut file) in rendered {
                            sftp.upload_file(&format!("{staged_path}/{name}"), &mut file, &mut progress)?;
                        }
                        sftp.upload_file(&format!("{staged_path}/{POSTER}"), &mut thumbnail, &mut progress)?;
                        sftp.upload(&format!("{staged_path}/{MANIFEST}"), &mut Cursor::new(&manifest), manifest.len() as u64, &mut progress)?;
                        source.check_unchanged(&path)?;
                        report(Progress::phase("committing"));
                        sftp.rename(&staged_path, &live_path, false)?;
                    }
                }
                report(Progress::phase("confirming"));
                require_commit(&mut sftp, &job.desired)?;
            }
            Action::Update => {
                if observed.as_ref() != Some(&job.desired) {
                    ensure!(
                        observed.as_ref().is_some() && observed.as_ref() == previous.map(|live| &live.manifest),
                        "The host revision changed. Restore the last confirmed publication before retrying"
                    );
                    sftp.require_posix_rename()?;
                    remove_stage(&mut sftp, &job.id, job.desired.format, &[])?;
                    sftp.mkdir(&staged_path)?;
                    let manifest = serde_json::to_vec(&job.desired)?;
                    let total = manifest.len() as u64;
                    let from = format!("{staged_path}/{MANIFEST}");
                    let to = format!("{live_path}/{MANIFEST}");
                    let mut sent = 0;
                    sftp.upload(&from, &mut Cursor::new(&manifest), total, |length| {
                        sent += length;
                        report(Progress { phase: "uploading", bytes: sent, total });
                    })?;
                    report(Progress::phase("committing"));
                    sftp.rename(&from, &to, true)?;
                }
                report(Progress::phase("confirming"));
                require_commit(&mut sftp, &job.desired)?;
            }
            Action::Unpublish => {
                if let Some(observed) = observed {
                    ensure!(observed == job.desired, "The host revision changed. Restore the last confirmed publication before retrying");
                    ensure!(sftp.lstat(&staged_path)?.is_none(), "The retirement path already exists on the host");
                    report(Progress::phase("committing"));
                    sftp.rename(&live_path, &staged_path, false)?;
                }
                report(Progress::phase("confirming"));
                ensure!(sftp.lstat(&live_path)?.is_none(), "The hosted directory is still live");
            }
        }

        let cleanup = (job.action != Action::Publish).then(|| Cleanup {
            id: job.id.clone(), host: job.host.clone(), format: job.desired.format, error: None,
            renditions: if job.action == Action::Unpublish { job.desired.renditions.clone() } else { Vec::new() },
        });
        {
            let db = self.db()?;
            let mut state = catalog::get(&db, id)?.publication;
            ensure!(state.pending.as_ref().is_some_and(|pending| pending.id == job.id), "The pending operation changed");
            state.error = None;
            state.pending = None;
            state.live = (job.action != Action::Unpublish).then(|| Live {
                manifest: job.desired.clone(), host: job.host.clone(),
            });
            if let Some(entry) = &cleanup {
                state.cleanup.push(entry.clone());
            }
            catalog::save_publication(&db, id, &state)?;
        }
        if let Some(entry) = cleanup {
            report(Progress::phase("cleanup"));
            let result = remove_stage(&mut sftp, &entry.id, entry.format, &entry.renditions);
            self.store_cleanup_result(id, &entry, &result)?;
        }
        Ok(())
    }

    fn store_cleanup_result(&self, id: &str, entry: &Cleanup, result: &Result<()>) -> Result<()> {
        let db = self.db()?;
        let mut state = catalog::get(&db, id)?.publication;
        match result {
            Ok(()) => state.cleanup.retain(|old| old.id != entry.id),
            Err(error) => {
                if let Some(old) = state.cleanup.iter_mut().find(|old| old.id == entry.id) {
                    old.error = Some(format!("{error:#}"));
                }
            }
        }
        catalog::save_publication(&db, id, &state)
    }
}

pub(crate) fn check_roots(sftp: &mut Sftp) -> Result<()> {
    for parent in ["published", "staging"] {
        ensure!(
            sftp.lstat(parent)?.is_some_and(|attributes| attributes.is_dir()),
            "The SFTP host must have sibling staging and published directories"
        );
    }
    Ok(())
}

fn read_commit(sftp: &mut Sftp, share_id: &str) -> Result<Option<Manifest>> {
    ensure!(valid_id(share_id), "Invalid share ID");
    let root = format!("published/{share_id}");
    let Some(dir) = sftp.lstat(&root)? else { return Ok(None) };
    ensure!(dir.is_dir(), "The hosted share path is not a directory");
    let path = format!("{root}/{MANIFEST}");
    let stat = sftp.lstat(&path)?.context("The hosted manifest is missing")?;
    let length = stat.len.context("The hosted manifest has no size")?;
    ensure!(stat.is_file() && length > 0 && length <= MAX_MANIFEST, "Invalid hosted manifest file");
    let manifest: Manifest = serde_json::from_slice(&sftp.read_small(&path, length)?).context("Read the hosted manifest")?;
    manifest.validate(share_id)?;
    let files = [manifest.format.file_name().to_owned(), POSTER.to_owned()];
    for name in files.into_iter().chain(manifest.renditions.iter().map(|part| part.file_name())) {
        ensure!(
            sftp.lstat(&format!("{root}/{name}"))?.is_some_and(|stat| stat.is_file() && stat.len.unwrap_or(0) > 0),
            "The committed media or thumbnail is missing"
        );
    }
    Ok(Some(manifest))
}

fn require_commit(sftp: &mut Sftp, wanted: &Manifest) -> Result<()> {
    ensure!(read_commit(sftp, &wanted.share_id)?.as_ref() == Some(wanted), "The hosted publication could not be confirmed");
    Ok(())
}

fn remove_stage(sftp: &mut Sftp, id: &str, format: Format, renditions: &[Rendition]) -> Result<()> {
    ensure!(valid_id(id), "Invalid staging ID");
    let root = format!("staging/{id}");
    let Some(stat) = sftp.lstat(&root)? else { return Ok(()) };
    ensure!(stat.is_dir(), "The staging entry is not a directory");
    let files = [MANIFEST.to_owned(), POSTER.to_owned(), format.file_name().to_owned()];
    for name in files.into_iter().chain(renditions.iter().map(|part| part.file_name())) {
        let path = format!("{root}/{name}");
        if sftp.lstat(&path)?.is_some() {
            sftp.remove(&path)?;
        }
    }
    sftp.rmdir(&root)?;
    Ok(())
}
