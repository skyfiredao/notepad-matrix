use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::files::DiskFile;
use crate::input::DisplayRevision;
use crate::workspace::{BufferId, CloseDisposition, Workspace};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileObservation {
    pub length: u64,
    pub modified: SystemTime,
    pub identity: Option<(u64, u64)>,
}

impl FileObservation {
    pub fn read(path: &Path) -> io::Result<Self> {
        let _access = crate::file_access::existing(path)?;
        let metadata = std::fs::metadata(path)?;
        if !metadata.is_file() {
            return Err(io::Error::other("The file should exist to be monitored."));
        }
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            Some((metadata.dev(), metadata.ino()))
        };
        #[cfg(not(unix))]
        let identity = None;
        Ok(Self {
            length: metadata.len(),
            modified: metadata.modified()?,
            identity,
        })
    }
}

struct Entry {
    path: PathBuf,
    observation: FileObservation,
    generation: u64,
}

#[derive(Clone)]
pub struct PollRequest {
    id: BufferId,
    path: PathBuf,
    observation: FileObservation,
    generation: u64,
    revision: DisplayRevision,
    codepage: Option<crate::files::ByteFormatCodePage>,
    unicode_format: Option<crate::files::UnicodeFormat>,
}

pub struct PollResult {
    request: PollRequest,
    result: io::Result<(FileObservation, Option<(DiskFile, crate::byte_buffer::ByteBuffer)>)>,
}

impl PollRequest {
    pub fn buffer_id(&self) -> BufferId {
        self.id
    }

    pub fn poll(self) -> PollResult {
        let observed = FileObservation::read(&self.path);
        self.poll_with_observation(observed)
    }

    pub fn poll_with_observation(self, observed: io::Result<FileObservation>) -> PollResult {
        let result = observed.and_then(|observation| {
            if observation == self.observation {
                return Ok((observation, None));
            }
            let loaded = DiskFile::load_selected_encoding_with_format(&self.path, self.unicode_format, self.codepage)?;
            if FileObservation::read(&self.path)? != observation {
                return Err(io::Error::other("monitored file changed while loading"));
            }
            Ok((observation, Some(loaded)))
        });
        PollResult {
            request: self,
            result,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonitorUpdate {
    Unchanged,
    Stale,
    Stopped { id: BufferId },
    Reloaded { id: BufferId, follow_tail: bool },
}

#[derive(Default)]
pub struct Monitoring {
    entries: BTreeMap<BufferId, Entry>,
    generation: u64,
    last_polled: Option<BufferId>,
}

impl Monitoring {
    pub fn restore(&mut self, workspace: &mut Workspace) -> Vec<String> {
        let ids = workspace
            .buffers()
            .iter()
            .filter(|buffer| buffer.is_monitoring())
            .map(|buffer| buffer.id())
            .collect::<Vec<_>>();
        let mut errors = Vec::new();
        for id in ids {
            if let Err(error) = self.start(workspace, id) {
                if let Some(buffer) = workspace.buffers_mut().find(|buffer| buffer.id() == id) {
                    buffer.set_monitoring(false);
                }
                errors.push(format!(
                    "buffer {}: monitoring could not resume: {error}",
                    id.0
                ));
            }
        }
        errors
    }
    pub fn is_monitoring(&self, id: BufferId) -> bool {
        self.entries.contains_key(&id)
    }

    pub fn start(&mut self, workspace: &mut Workspace, id: BufferId) -> io::Result<()> {
        let buffer = workspace
            .buffers_mut()
            .find(|buffer| buffer.id() == id)
            .ok_or_else(|| io::Error::other("monitoring buffer no longer exists"))?;
        let file = buffer
            .disk_file
            .as_ref()
            .ok_or_else(|| io::Error::other("The file should exist to be monitored."))?;
        let observation = if let Some(modified) = file.original_modified() {
            let _ = FileObservation::read(file.path())?;
            FileObservation {
                length: file.loaded_len() as u64,
                modified,
                identity: file.identity(),
            }
        } else {
            FileObservation::read(file.path())?
        };
        if buffer.is_modified() {
            return Err(io::Error::other(
                "The document is dirty. Please save the modification before monitoring it.",
            ));
        }
        let generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| io::Error::other("monitoring generation exhausted"))?;
        self.entries.insert(
            id,
            Entry {
                path: file.path().to_owned(),
                observation,
                generation,
            },
        );
        self.generation = generation;
        buffer.editor.set_read_only(true);
        buffer.set_monitoring(true);
        Ok(())
    }

    pub fn stop(&mut self, workspace: &mut Workspace, id: BufferId) {
        if self.entries.remove(&id).is_some()
            && let Some(buffer) = workspace.buffers_mut().find(|buffer| buffer.id() == id)
        {
            buffer.set_monitoring(false);
            let read_only = buffer
                .disk_file
                .as_ref()
                .is_some_and(|file| file.is_read_only())
                || buffer.is_user_read_only();
            buffer.editor.set_read_only(read_only);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn requests(&mut self, workspace: &mut Workspace) -> Vec<PollRequest> {
        let mut invalid = Vec::new();
        for (&id, entry) in &mut self.entries {
            let Some(file) = workspace
                .buffers()
                .iter()
                .find(|buffer| buffer.id() == id)
                .and_then(|buffer| buffer.disk_file.as_ref())
            else {
                invalid.push(id);
                continue;
            };
            if file.path() != entry.path {
                entry.path = file.path().to_owned();
            }
        }
        for id in invalid {
            self.stop(workspace, id);
        }
        let cursor = self.last_polled.unwrap_or(BufferId(0));
        let ordered = self
            .entries
            .iter()
            .filter(|(id, _)| **id > cursor)
            .chain(self.entries.iter().filter(|(id, _)| **id <= cursor));
        let requests: Vec<_> = ordered
            .filter_map(|(&id, entry)| {
                let buffer = workspace
                    .buffers()
                    .iter()
                    .find(|buffer| buffer.id() == id)?;
                if buffer.is_modified() || buffer.editor.has_composition() {
                    return None;
                }
                let codepage = buffer
                    .disk_file
                    .as_ref()
                    .and_then(DiskFile::byte_code_page)
                    .or_else(|| buffer.byte_code_page());
                let unicode_format = codepage.is_none().then(|| {
                    buffer
                        .disk_file
                        .as_ref()
                        .and_then(DiskFile::explicit_unicode_format)
                }).flatten();
                Some(PollRequest {
                    id,
                    path: entry.path.clone(),
                    observation: entry.observation.clone(),
                    generation: entry.generation,
                    revision: buffer.editor.display_revision(),
                    codepage,
                    unicode_format,
                })
            })
            .take(16)
            .collect();
        self.last_polled = requests.last().map(|request| request.id);
        requests
    }

    pub fn apply(
        &mut self,
        workspace: &mut Workspace,
        result: PollResult,
    ) -> io::Result<MonitorUpdate> {
        let PollResult { request, result } = result;
        let id = request.id;
        let Some(entry) = self.entries.get(&id) else {
            return Ok(MonitorUpdate::Stale);
        };
        if entry.generation != request.generation || entry.observation != request.observation {
            return Ok(MonitorUpdate::Stale);
        }
        let Some(buffer) = workspace.buffers().iter().find(|buffer| buffer.id() == id) else {
            self.stop(workspace, id);
            return Ok(MonitorUpdate::Stale);
        };
        if !buffer
            .disk_file
            .as_ref()
            .is_some_and(|file| file.path() == request.path)
            || buffer.editor.display_revision() != request.revision
        {
            return Ok(MonitorUpdate::Stale);
        }
        if buffer.is_modified() || buffer.editor.has_composition() {
            return Err(io::Error::other(
                "monitoring reload refused: buffer has unsaved changes",
            ));
        }
        let (observation, loaded) = match result {
            Ok(result) => result,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.stop(workspace, id);
                return Ok(MonitorUpdate::Stopped { id });
            }
            Err(error) => return Err(error),
        };
        let Some((file, bytes)) = loaded else {
            return Ok(MonitorUpdate::Unchanged);
        };
        let primary_active = workspace.active_id_in_view(crate::workspace::ViewId::Primary) == Some(id);
        let secondary_active = workspace.active_id_in_view(crate::workspace::ViewId::Secondary) == Some(id);
        let follow_tail = primary_active || secondary_active;
        workspace
            .reload_buffer_bytes(id, file, bytes, CloseDisposition::IfUnmodified)
            .map_err(|error| io::Error::other(error.to_string()))?;
        if let Some(buffer) = workspace.buffers_mut().find(|buffer| buffer.id() == id) {
            buffer.editor.set_read_only(true);
        }
        if primary_active
            && let Some(editor) = workspace.editor_in_view_mut(crate::workspace::ViewId::Primary, id)
        {
            editor
                .move_to_document_edge(true, false)
                .map_err(|error| io::Error::other(error.to_string()))?;
        }
        if secondary_active
            && let Some(editor) = workspace.editor_in_view_mut(crate::workspace::ViewId::Secondary, id)
        {
            editor
                .move_to_document_edge(true, false)
                .map_err(|error| io::Error::other(error.to_string()))?;
        }
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.observation = observation;
        }
        Ok(MonitorUpdate::Reloaded { id, follow_tail })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoDetectionOptions {
    pub mode: u8,
    pub update_silently: bool,
    pub go_to_end: bool,
}

impl Default for AutoDetectionOptions {
    fn default() -> Self { Self { mode: 0,update_silently: false,go_to_end: false } }
}

impl AutoDetectionOptions {
    pub fn from_settings(settings: &serde_json::Value) -> io::Result<Self> {
        let value = match settings.get("FileAutoDetection") {
            None => 0,
            Some(value) => value.as_u64().filter(|value| *value <= 15).ok_or_else(|| io::Error::other("FileAutoDetection must be a bitmask from 0 to 15"))?,
        };
        Ok(Self { mode: if value & 1 != 0 { 1 } else if value & 2 != 0 { 2 } else { 0 },update_silently: value & 4 != 0,go_to_end: value & 8 != 0 })
    }
}

#[derive(Default)]
pub struct AutoDetection {
    options: AutoDetectionOptions,
    observations: BTreeMap<BufferId,(PathBuf,Option<FileObservation>,bool,Option<SystemTime>)>,
    failed_reloads: std::collections::BTreeSet<BufferId>,
    generation: u64,
}

pub struct AutoDetectionRequest {
    id: BufferId,
    path: PathBuf,
    previous: Option<FileObservation>,
    read_only: bool,
    check_readable: bool,
    generation: u64,
    revision: DisplayRevision,
}

pub struct AutoDetectionResult {
    request: AutoDetectionRequest,
    observed: io::Result<(Option<FileObservation>,bool,bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoChange {
    Modified(BufferId),
    Deleted(BufferId),
    ReadOnly(BufferId,bool),
}

impl AutoDetectionRequest {
    pub fn poll(self) -> AutoDetectionResult {
        let observed = match std::fs::metadata(&self.path) {
            Ok(metadata) => FileObservation::read(&self.path).map(|observation| {
                let readable = !self.check_readable || std::fs::File::open(&self.path).is_ok();
                (Some(observation),metadata.permissions().readonly(),readable)
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok((None,true,false)),
            Err(error) => Err(error),
        };
        AutoDetectionResult { request:self,observed }
    }
}

impl AutoDetection {
    pub fn configure(&mut self,options: AutoDetectionOptions) {
        if self.options != options {
            self.options = options;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    pub fn options(&self) -> AutoDetectionOptions { self.options }

    pub fn forget(&mut self, id: BufferId) {
        self.observations.remove(&id);
        self.failed_reloads.remove(&id);
    }

    pub fn mark_reload_failed(&mut self, id: BufferId) {
        self.failed_reloads.insert(id);
    }

    pub fn requests(&mut self,workspace: &Workspace) -> Vec<AutoDetectionRequest> {
        self.observations.retain(|id,_| workspace.buffers().iter().any(|buffer| buffer.id() == *id));
        self.failed_reloads.retain(|id| workspace.buffers().iter().any(|buffer| buffer.id() == *id));
        if self.options.mode == 0 { return Vec::new(); }
        let mut requests = Vec::new();
        for buffer in workspace.buffers() {
            if buffer.is_monitoring() || buffer.editor.has_composition()
                || (self.options.mode == 2 && buffer.id() != workspace.active().id()) { continue; }
            let Some(file) = &buffer.disk_file else { continue; };
            let baseline = file.original_modified().map(|modified| FileObservation { length:file.loaded_len() as u64,modified,identity:file.identity() });
            let entry = self.observations.entry(buffer.id()).or_insert_with(|| (file.path().to_owned(),baseline.clone(),file.is_read_only(),file.original_modified()));
            if entry.0 != file.path() || entry.3 != file.original_modified() {
                *entry = (file.path().to_owned(),baseline,file.is_read_only(),file.original_modified());
                self.failed_reloads.remove(&buffer.id());
            }
            requests.push(AutoDetectionRequest { id:buffer.id(),path:file.path().to_owned(),previous:entry.1.clone(),read_only:entry.2,check_readable:self.failed_reloads.contains(&buffer.id()),generation:self.generation,revision:buffer.editor.display_revision() });
        }
        requests
    }

    pub fn apply(&mut self,workspace: &mut Workspace,result: AutoDetectionResult) -> io::Result<Option<AutoChange>> {
        let request = result.request;
        if request.generation != self.generation { return Ok(None); }
        let Some(buffer) = workspace.buffers_mut().find(|buffer| buffer.id() == request.id) else { return Ok(None); };
        if buffer.editor.display_revision() != request.revision
            || !buffer.disk_file.as_ref().is_some_and(|file| file.path() == request.path) { return Ok(None); }
        let (observation,read_only,readable) = result.observed?;
        let Some(entry) = self.observations.get_mut(&request.id) else { return Ok(None); };
        if entry.1 != request.previous { return Ok(None); }
        entry.1 = observation.clone();
        if observation != request.previous {
            self.failed_reloads.remove(&request.id);
            if observation.is_none()
                && !buffer.disk_file.as_ref().is_some_and(DiskFile::is_placeholder) {
                workspace.mark_deleted_file(request.id);
            }
            return Ok(Some(if observation.is_none() { AutoChange::Deleted(request.id) } else { AutoChange::Modified(request.id) }));
        }
        if request.check_readable && readable {
            self.failed_reloads.remove(&request.id);
            return Ok(Some(AutoChange::Modified(request.id)));
        }
        entry.2 = read_only;
        if request.read_only != read_only {
            let user_read_only = buffer.is_user_read_only();
            if let Some(file) = &mut buffer.disk_file {
                let metadata = std::fs::metadata(file.path())?;
                file.refresh_recovery_read_only(&metadata);
            }
            buffer.set_user_read_only(user_read_only);
            return Ok(Some(AutoChange::ReadOnly(request.id,read_only)));
        }
        Ok(None)
    }
}
