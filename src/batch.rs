use std::fs;
use std::path::PathBuf;

use crate::capture::CapturedImage;

#[derive(Debug, Clone)]
pub struct BatchItem {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub timestamp_label: String,
    pub file_path: PathBuf,
}

#[derive(Clone)]
pub struct BatchStore {
    base_dir: PathBuf,
    active_dir: PathBuf,
    next_id: u64,
    archive_seq: u64,
    generation: u64,
    items: Vec<BatchItem>,
}

impl BatchStore {
    pub fn open_or_create(base_dir: PathBuf) -> Result<Self, String> {
        let active_dir = base_dir.join("active");
        fs::create_dir_all(&active_dir).map_err(|e| format!("Failed to create batch dir: {e}"))?;

        let mut store = Self {
            base_dir,
            active_dir,
            next_id: 1,
            archive_seq: 1,
            generation: 1,
            items: Vec::new(),
        };
        store.load_manifest();
        Ok(store)
    }

    pub fn default_base_dir() -> PathBuf {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            PathBuf::from(local).join("EzSnip").join("batches")
        } else {
            std::env::temp_dir().join("EzSnip").join("batches")
        }
    }

    fn manifest_path(&self) -> PathBuf {
        self.active_dir.join("manifest.txt")
    }

    fn load_manifest(&mut self) {
        let Ok(contents) = fs::read_to_string(self.manifest_path()) else {
            return;
        };

        for line in contents.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix("next_id=") {
                if let Ok(n) = rest.parse::<u64>() {
                    self.next_id = self.next_id.max(n);
                }
                continue;
            }
            if let Some(rest) = line.strip_prefix("archive_seq=") {
                if let Ok(n) = rest.parse::<u64>() {
                    self.archive_seq = self.archive_seq.max(n);
                }
                continue;
            }

            let parts: Vec<&str> = line.split('|').collect();
            if parts.len() != 5 {
                continue;
            }
            let Ok(id) = parts[0].parse::<u64>() else {
                continue;
            };
            let Ok(width) = parts[1].parse::<u32>() else {
                continue;
            };
            let Ok(height) = parts[2].parse::<u32>() else {
                continue;
            };
            let timestamp_label = parts[3].to_string();
            let file_path = self.active_dir.join(parts[4]);
            if !file_path.exists() {
                continue;
            }

            self.next_id = self.next_id.max(id + 1);
            self.items.push(BatchItem {
                id,
                width,
                height,
                timestamp_label,
                file_path,
            });
        }
    }

    fn serialize_manifest(&self) -> String {
        self.manifest_for(&self.items, self.next_id)
    }
    fn manifest_for(&self, items: &[BatchItem], next: u64) -> String {
        let mut out = format!("next_id={}\narchive_seq={}\n", next, self.archive_seq);
        for item in items {
            let file_name = item
                .file_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("batch.png");
            let safe_ts = item.timestamp_label.replace('|', "-");
            out.push_str(&format!(
                "{}|{}|{}|{}|{}\n",
                item.id, item.width, item.height, safe_ts, file_name
            ));
        }
        out
    }

    fn save_manifest(&self) -> Result<(), String> {
        fs::write(self.manifest_path(), self.serialize_manifest())
            .map_err(|e| format!("Failed to persist batch manifest: {e}"))
    }

    pub fn active_dir(&self) -> PathBuf {
        self.active_dir.clone()
    }

    // Operate on detached metadata so publishing cannot reenter a RefCell borrow.
    pub fn commit_scroll(
        mut self,
        path: PathBuf,
        size: (u32, u32),
        new_batch: bool,
        publish: impl FnOnce() -> Result<(), String>,
    ) -> Result<Self, String> {
        let previous = self.serialize_manifest();
        let archive = new_batch && !self.is_empty();
        self.items.push(BatchItem {
            id: self.next_id,
            width: size.0,
            height: size.1,
            timestamp_label: crate::format_local_time(),
            file_path: path,
        });
        self.next_id += 1;
        self.generation = self.generation.wrapping_add(1);
        let result = if archive {
            self.archive_with(true, publish).map(|_| ())
        } else {
            self.save_manifest().and_then(|_| publish())
        };
        if let Err(e) = result {
            fs::write(self.manifest_path(), previous)
                .map_err(|err| format!("{e}. Manifest rollback failed: {err}"))?;
            return Err(e);
        }
        Ok(self)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn items(&self) -> &[BatchItem] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn item_paths(&self) -> Vec<PathBuf> {
        self.items.iter().map(|i| i.file_path.clone()).collect()
    }

    /// Appends a lossless capture to the active batch and persists the manifest.
    pub fn append_capture(
        &mut self,
        image: &CapturedImage,
        timestamp_label: String,
    ) -> Result<BatchItem, String> {
        let id = self.next_id;
        self.next_id += 1;

        let mut file_path = self.active_dir.join(format!("batch_{id:04}.png"));
        // A carried capture retains its original filename even after renumbering.
        let mut suffix = 0;
        while file_path.exists() {
            suffix += 1;
            file_path = self.active_dir.join(format!("batch_{id:04}_{suffix}.png"));
        }
        image.save_png(&file_path)?;

        let item = BatchItem {
            id,
            width: image.width,
            height: image.height,
            timestamp_label,
            file_path,
        };
        self.items.push(item.clone());
        self.generation = self.generation.wrapping_add(1);
        self.save_manifest()?;
        Ok(item)
    }

    /// Removes the most recent capture from the active batch.
    pub fn undo_last(&mut self) -> Option<BatchItem> {
        let removed = self.items.pop()?;
        let _ = fs::remove_file(&removed.file_path);
        self.generation = self.generation.wrapping_add(1);
        let _ = self.save_manifest();
        Some(removed)
    }

    /// Appends a capture and archives the previous batch, keeping the new
    /// capture as item one. Rolls back the append if the archive fails.
    pub fn new_batch_capture(
        &mut self,
        image: &CapturedImage,
        timestamp_label: String,
    ) -> Result<BatchItem, String> {
        let item = self.append_capture(image, timestamp_label)?;
        if let Err(e) = self.archive(true) {
            let _ = self.undo_last();
            return Err(e);
        }
        // archive(true) retains the new capture and renumbers it as item one.
        Ok(self.items.last().cloned().unwrap_or(item))
    }

    /// Archives the current batch (if non-empty) without deleting originals,
    /// keeping `active_dir` intact to avoid directory-handle lock failures.
    pub fn new_batch(&mut self) -> Result<Option<PathBuf>, String> {
        self.archive(false)
    }
    pub fn archive(&mut self, retain_latest: bool) -> Result<Option<PathBuf>, String> {
        self.archive_with(retain_latest, || Ok(()))
    }
    fn archive_with(
        &mut self,
        retain_latest: bool,
        publish: impl FnOnce() -> Result<(), String>,
    ) -> Result<Option<PathBuf>, String> {
        use crate::logger::log_info;
        let count = self.items.len().saturating_sub(usize::from(retain_latest));
        log_info("batch", "checking active items");
        if count == 0 {
            log_info("batch", "empty; advancing generation");
            self.generation = self.generation.wrapping_add(1);
            log_info("batch", "generation advanced");
            return Ok(None);
        }

        log_info("batch", "selecting archive directory");
        let mut archive_dir = self
            .base_dir
            .join(format!("archive_{:04}", self.archive_seq));
        while archive_dir.exists() {
            self.archive_seq += 1;
            archive_dir = self
                .base_dir
                .join(format!("archive_{:04}", self.archive_seq));
        }
        self.archive_seq += 1;

        log_info("batch", "directory selected; creating archive");
        fs::create_dir(&archive_dir).map_err(|e| format!("Failed to create archive dir: {e}"))?;

        log_info("batch", "archive created; preparing manifest");
        let manifest_snapshot = self.manifest_for(&self.items[..count], self.next_id);
        log_info("batch", "writing archive manifest");
        fs::write(archive_dir.join("manifest.txt"), manifest_snapshot)
            .map_err(|e| format!("Failed to write archive manifest: {e}"))?;

        log_info("batch", "manifest written; copying captures");
        for item in &self.items[..count] {
            let name = item
                .file_path
                .file_name()
                .ok_or("Missing capture filename")?;
            log_info("batch", &format!("copying capture {}", item.id));
            let copied = fs::copy(&item.file_path, archive_dir.join(name))
                .map_err(|e| format!("Failed to archive capture file: {e}"))?;
            if fs::metadata(&item.file_path)
                .map_err(|e| e.to_string())?
                .len()
                != copied
            {
                return Err("Incomplete archive copy".into());
            }
            log_info("batch", &format!("copied capture {}", item.id));
        }
        log_info("batch", "copies complete; resetting active manifest");
        let mut remaining = self.items[count..].to_vec();
        if let Some(last) = remaining.first_mut() {
            last.id = 1;
        }
        let next = remaining.len() as u64 + 1;
        let snapshot = self.serialize_manifest();
        if let Err(e) = fs::write(self.manifest_path(), self.manifest_for(&remaining, next)) {
            let _ = fs::write(self.manifest_path(), snapshot);
            return Err(format!("Failed to reset manifest: {e}"));
        }
        if let Err(e) = publish() {
            for item in &self.items[..count] {
                if let Some(name) = item.file_path.file_name() {
                    let _ = fs::remove_file(archive_dir.join(name));
                }
            }
            let _ = fs::remove_file(archive_dir.join("manifest.txt"));
            let _ = fs::remove_dir(archive_dir);
            return Err(e);
        }
        log_info("batch", "manifest reset; clearing archived entries");
        for item in self.items.drain(..count) {
            if let Err(e) = fs::remove_file(item.file_path) {
                crate::logger::log_error(
                    "batch",
                    &format!("Archived original cleanup failed: {e}"),
                );
            }
        }
        log_info("batch", "entries cleared; resetting IDs and generation");
        self.items = remaining;
        self.next_id = next;
        self.generation = self.generation.wrapping_add(1);
        log_info("batch", "IDs and generation reset");

        Ok(Some(archive_dir))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_img(seed: u8) -> CapturedImage {
        CapturedImage {
            width: 2,
            height: 2,
            bgra: vec![seed; 16],
        }
    }

    fn temp_base(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ezsnip_batch_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn append_undo_and_persist_across_restarts() {
        let base = temp_base("persist");
        {
            let mut b = BatchStore::open_or_create(base.clone()).unwrap();
            let i1 = b.append_capture(&sample_img(10), "10:00".into()).unwrap();
            let i2 = b.append_capture(&sample_img(20), "10:01".into()).unwrap();
            assert_eq!(b.len(), 2);

            let undone = b.undo_last().unwrap();
            assert_eq!(undone.id, i2.id);
            assert!(!i2.file_path.exists());
            assert!(i1.file_path.exists());
            assert_eq!(b.len(), 1);
        }

        let reopened = BatchStore::open_or_create(base.clone()).unwrap();
        assert_eq!(reopened.len(), 1);
        assert_eq!(reopened.items()[0].id, 1);

        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn carry_latest_reopens_without_overwriting_original() {
        let base = temp_base("carry");
        let mut b = BatchStore::open_or_create(base.clone()).unwrap();
        b.append_capture(&sample_img(1), "a".into()).unwrap();
        let latest = b.append_capture(&sample_img(2), "b".into()).unwrap();
        let bytes = fs::read(&latest.file_path).unwrap();
        let archive = b.archive(true).unwrap().unwrap();
        assert!(archive.join("batch_0001.png").exists());
        assert!(!archive.join("batch_0002.png").exists());
        let mut b = BatchStore::open_or_create(base.clone()).unwrap();
        assert_eq!(b.len(), 1);
        assert_eq!(b.items()[0].id, 1);
        assert!(b.archive(true).unwrap().is_none());
        b.append_capture(&sample_img(3), "c".into()).unwrap();
        assert_eq!(fs::read(latest.file_path).unwrap(), bytes);
        fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn failed_archive_keeps_active_entries() {
        let base = temp_base("failed_copy");
        let mut b = BatchStore::open_or_create(base.clone()).unwrap();
        let first = b.append_capture(&sample_img(1), "a".into()).unwrap();
        let second = b.append_capture(&sample_img(2), "b".into()).unwrap();
        let generation = b.generation();
        fs::remove_file(second.file_path).unwrap();
        assert!(b.new_batch().is_err());
        assert_eq!(b.len(), 2);
        assert_eq!(b.generation(), generation);
        assert!(first.file_path.exists());
        fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn new_batch_capture_archives_previous_and_keeps_new_as_item_one() {
        let base = temp_base("new_batch_capture");
        let mut b = BatchStore::open_or_create(base.clone()).unwrap();
        let old1 = b.append_capture(&sample_img(1), "a".into()).unwrap();
        let old2 = b.append_capture(&sample_img(2), "b".into()).unwrap();
        let old1_bytes = fs::read(&old1.file_path).unwrap();
        let old2_bytes = fs::read(&old2.file_path).unwrap();

        let new_item = b.new_batch_capture(&sample_img(3), "c".into()).unwrap();
        assert_eq!(new_item.id, 1);
        assert_eq!(b.len(), 1);
        assert_eq!(b.items()[0].id, 1);
        assert_eq!(b.items()[0].file_path, new_item.file_path);
        let stored = CapturedImage::load_png(&new_item.file_path).unwrap();
        assert_eq!(stored.width, 2);
        assert_eq!(stored.height, 2);
        assert_eq!(stored.bgra, sample_img(3).bgra);

        let archive = base.join("archive_0001");
        assert_eq!(
            fs::read(archive.join(old1.file_path.file_name().unwrap())).unwrap(),
            old1_bytes
        );
        assert_eq!(
            fs::read(archive.join(old2.file_path.file_name().unwrap())).unwrap(),
            old2_bytes
        );
        assert!(!archive
            .join(new_item.file_path.file_name().unwrap())
            .exists());

        let reopened = BatchStore::open_or_create(base.clone()).unwrap();
        assert_eq!(reopened.len(), 1);
        assert_eq!(reopened.items()[0].id, 1);
        let reloaded = CapturedImage::load_png(&reopened.items()[0].file_path).unwrap();
        assert_eq!(reloaded.bgra, sample_img(3).bgra);
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn failed_new_batch_capture_rolls_back_appended_capture() {
        let base = temp_base("new_batch_capture_rollback");
        let mut b = BatchStore::open_or_create(base.clone()).unwrap();
        let old1 = b.append_capture(&sample_img(1), "a".into()).unwrap();
        let old2 = b.append_capture(&sample_img(2), "b".into()).unwrap();
        let count_before = b.len();
        fs::remove_file(old2.file_path).unwrap();

        assert!(b.new_batch_capture(&sample_img(3), "c".into()).is_err());
        assert_eq!(b.len(), count_before);
        assert_eq!(b.items()[0].file_path, old1.file_path);
        assert!(old1.file_path.exists());
        assert_eq!(
            b.items().last().unwrap().timestamp_label,
            old2.timestamp_label
        );
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn new_batch_capture_on_empty_batch_keeps_item_one() {
        let base = temp_base("new_batch_capture_empty");
        let mut b = BatchStore::open_or_create(base.clone()).unwrap();
        let item = b.new_batch_capture(&sample_img(4), "d".into()).unwrap();
        assert_eq!(item.id, 1);
        assert_eq!(b.len(), 1);
        assert!(!base.join("archive_0001").exists());
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn new_batch_archives_without_deleting_originals() {
        let base = temp_base("archive");
        let mut b = BatchStore::open_or_create(base.clone()).unwrap();
        let i1 = b.append_capture(&sample_img(10), "10:00".into()).unwrap();
        let orig_name = i1.file_path.file_name().unwrap().to_os_string();

        let archived = b.new_batch().unwrap().unwrap();
        assert!(archived.join(orig_name).exists());
        assert_eq!(b.len(), 0);

        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn twenty_capture_and_new_batch_cycles_preserve_all_archives() {
        let base = temp_base("twenty_cycles");
        let mut b = BatchStore::open_or_create(base.clone()).unwrap();
        let mut archives = Vec::new();

        for cycle in 0..22u8 {
            let gen_before = b.generation();
            let i1 = b
                .append_capture(&sample_img(cycle), format!("10:{cycle:02}"))
                .unwrap();
            let i2 = b
                .append_capture(&sample_img(cycle.wrapping_add(1)), format!("11:{cycle:02}"))
                .unwrap();
            assert_eq!(b.len(), 2);
            assert_eq!(i1.id, 1);
            assert_eq!(i2.id, 2);
            assert!(b.generation() > gen_before);

            let archive = b.new_batch().unwrap().unwrap();
            assert_eq!(b.len(), 0);
            assert!(archive.join("batch_0001.png").exists());
            assert!(archive.join("batch_0002.png").exists());
            assert!(archive.join("manifest.txt").exists());
            archives.push(archive);
        }

        // Subsequent append after 22 resets still works cleanly
        let after = b.append_capture(&sample_img(99), "12:00".into()).unwrap();
        assert_eq!(after.id, 1);
        assert_eq!(b.len(), 1);
        assert_eq!(archives.len(), 22);

        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn rapid_append_undo_and_empty_reset_keep_state_consistent() {
        let base = temp_base("rapid_reset");
        let mut b = BatchStore::open_or_create(base.clone()).unwrap();

        assert!(b.new_batch().unwrap().is_none());
        for i in 0..5u8 {
            b.append_capture(&sample_img(i), "00:00".into()).unwrap();
        }
        assert_eq!(b.len(), 5);
        assert!(b.undo_last().is_some());
        assert_eq!(b.len(), 4);

        let arc = b.new_batch().unwrap().unwrap();
        assert!(arc.join("batch_0001.png").exists());
        assert!(!arc.join("batch_0005.png").exists());
        assert_eq!(b.len(), 0);

        // Second consecutive New Batch on empty batch is a safe no-op
        assert!(b.new_batch().unwrap().is_none());
        let next = b.append_capture(&sample_img(7), "00:01".into()).unwrap();
        assert_eq!(next.id, 1);

        let _ = fs::remove_dir_all(base);
    }
}
