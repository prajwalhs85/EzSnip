use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::PathBuf;

use crate::capture::CapturedImage;

/// Computes a fast 64-bit FNV-1a hash of image dimensions and BGRA pixels.
pub fn hash_image(image: &CapturedImage) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf29ce484222325;
    const FNV_PRIME: u64 = 0x100000001b3;

    let mut hash = FNV_OFFSET;
    for b in image.width.to_le_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    for b in image.height.to_le_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    for &b in &image.bgra {
        hash ^= b as u64;
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

/// Bounded in-memory thumbnail cache to keep RAM usage predictable across large sessions.
#[derive(Debug)]
pub struct ThumbnailCache {
    capacity: usize,
    order: VecDeque<u64>,
    entries: HashMap<u64, CapturedImage>,
}

impl ThumbnailCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            order: VecDeque::new(),
            entries: HashMap::new(),
        }
    }

    pub fn insert(&mut self, id: u64, thumb: CapturedImage) {
        if self.entries.contains_key(&id) {
            self.order.retain(|&x| x != id);
            self.order.push_back(id);
            self.entries.insert(id, thumb);
            return;
        }
        while self.entries.len() >= self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(id);
        self.entries.insert(id, thumb);
    }

    pub fn get(&self, id: u64) -> Option<&CapturedImage> {
        self.entries.get(&id)
    }

    pub fn remove(&mut self, id: u64) {
        if self.entries.remove(&id).is_some() {
            self.order.retain(|&x| x != id);
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[derive(Debug, Clone)]
pub struct CollectionItem {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub timestamp_label: String,
    pub content_hash: u64,
    pub duplicate_of: Option<u64>,
    pub file_path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct AddCaptureOutcome {
    pub item: CollectionItem,
    pub session_count: usize,
}

pub struct SessionCollection {
    session_dir: PathBuf,
    next_id: u64,
    items: Vec<CollectionItem>,
    thumbnails: ThumbnailCache,
    thumb_max_w: u32,
    thumb_max_h: u32,
    max_items: Option<usize>,
}

impl SessionCollection {
    /// Opens the persistent active session directory, restoring any saved captures
    /// from `manifest.txt` in chronological order.
    pub fn open_or_create(
        base_dir: PathBuf,
        thumb_cache_capacity: usize,
        thumb_max_w: u32,
        thumb_max_h: u32,
        max_items: Option<usize>,
    ) -> Result<Self, String> {
        let session_dir = base_dir.join("active");
        fs::create_dir_all(&session_dir)
            .map_err(|e| format!("Failed to create persistent session dir: {e}"))?;

        let mut col = Self {
            session_dir,
            next_id: 1,
            items: Vec::new(),
            thumbnails: ThumbnailCache::new(thumb_cache_capacity),
            thumb_max_w,
            thumb_max_h,
            max_items,
        };
        col.load_manifest();
        col.apply_retention_policy();
        Ok(col)
    }

    pub fn default_base_dir() -> PathBuf {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            PathBuf::from(local).join("EzSnip").join("sessions")
        } else {
            std::env::temp_dir().join("EzSnip").join("sessions")
        }
    }

    fn manifest_path(&self) -> PathBuf {
        self.session_dir.join("manifest.txt")
    }

    fn load_manifest(&mut self) {
        let path = self.manifest_path();
        let Ok(contents) = fs::read_to_string(&path) else {
            return;
        };

        for line in contents.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix("next_id=") {
                if let Ok(nid) = rest.parse::<u64>() {
                    self.next_id = self.next_id.max(nid);
                }
                continue;
            }

            let parts: Vec<&str> = line.split('|').collect();
            if parts.len() != 7 {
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
            let Ok(content_hash) = parts[4].parse::<u64>() else {
                continue;
            };
            let duplicate_of = if parts[5].is_empty() {
                None
            } else {
                parts[5].parse::<u64>().ok()
            };
            let file_path = self.session_dir.join(parts[6]);
            if !file_path.exists() {
                continue;
            }

            self.next_id = self.next_id.max(id + 1);
            self.items.push(CollectionItem {
                id,
                width,
                height,
                timestamp_label,
                content_hash,
                duplicate_of,
                file_path,
            });
        }
    }

    fn save_manifest(&self) -> Result<(), String> {
        let mut out = format!("next_id={}\n", self.next_id);
        for item in &self.items {
            let file_name = item
                .file_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("capture.png");
            let dup = item.duplicate_of.map(|d| d.to_string()).unwrap_or_default();
            let safe_ts = item.timestamp_label.replace('|', "-");
            out.push_str(&format!(
                "{}|{}|{}|{}|{}|{}|{}\n",
                item.id, item.width, item.height, safe_ts, item.content_hash, dup, file_name
            ));
        }
        fs::write(self.manifest_path(), out)
            .map_err(|e| format!("Failed to persist session manifest: {e}"))
    }

    pub fn items(&self) -> &[CollectionItem] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn find_by_id(&self, id: u64) -> Option<&CollectionItem> {
        self.items.iter().find(|i| i.id == id)
    }

    /// Adds a captured image to the active session in chronological order,
    /// persisting it losslessly as PNG and detecting exact duplicates without discarding.
    pub fn add_capture(
        &mut self,
        image: &CapturedImage,
        timestamp_label: String,
    ) -> Result<AddCaptureOutcome, String> {
        let content_hash = hash_image(image);
        let duplicate_of = self.find_exact_duplicate(image, content_hash);

        let id = self.next_id;
        self.next_id += 1;

        let file_path = self.session_dir.join(format!("capture_{id:04}.png"));
        image.save_png(&file_path)?;

        let thumb = image.scaled_to_fit(self.thumb_max_w, self.thumb_max_h);
        self.thumbnails.insert(id, thumb);

        let item = CollectionItem {
            id,
            width: image.width,
            height: image.height,
            timestamp_label,
            content_hash,
            duplicate_of,
            file_path,
        };
        self.items.push(item.clone());
        self.apply_retention_policy();
        self.save_manifest()?;

        Ok(AddCaptureOutcome {
            item,
            session_count: self.items.len(),
        })
    }

    /// Updates the history retention limit and safely prunes only oldest history items.
    /// Never touches active or archived batches.
    pub fn set_max_items(&mut self, max_items: Option<usize>) -> usize {
        self.max_items = max_items;
        let before = self.items.len();
        self.apply_retention_policy();
        before.saturating_sub(self.items.len())
    }

    fn apply_retention_policy(&mut self) -> usize {
        let Some(max_items) = self.max_items else {
            return 0;
        };
        let mut removed = 0;
        while self.items.len() > max_items {
            let oldest = self.items.remove(0);
            self.thumbnails.remove(oldest.id);
            let _ = fs::remove_file(&oldest.file_path);
            removed += 1;
        }
        if removed > 0 {
            let _ = self.save_manifest();
        }
        removed
    }

    fn find_exact_duplicate(&self, image: &CapturedImage, content_hash: u64) -> Option<u64> {
        for existing in &self.items {
            if existing.width == image.width
                && existing.height == image.height
                && existing.content_hash == content_hash
            {
                if let Ok(loaded) = CapturedImage::load_png(&existing.file_path) {
                    if loaded.bgra == image.bgra {
                        return Some(existing.id);
                    }
                }
            }
        }
        None
    }

    /// Returns a cached thumbnail, lazily regenerating it from lossless session storage if evicted.
    pub fn get_or_load_thumbnail(&mut self, id: u64) -> Option<&CapturedImage> {
        if self.thumbnails.get(id).is_none() {
            let path = self.find_by_id(id)?.file_path.clone();
            if let Ok(full) = CapturedImage::load_png(&path) {
                let thumb = full.scaled_to_fit(self.thumb_max_w, self.thumb_max_h);
                self.thumbnails.insert(id, thumb);
            }
        }
        self.thumbnails.get(id)
    }

    pub fn load_full_image(&self, id: u64) -> Result<CapturedImage, String> {
        let item = self
            .find_by_id(id)
            .ok_or_else(|| format!("Capture #{id} not found in session"))?;
        CapturedImage::load_png(&item.file_path)
    }

    /// Reorders an item by `delta` (`-1` = earlier, `+1` = later).
    pub fn move_item(&mut self, id: u64, delta: isize) -> bool {
        let Some(pos) = self.items.iter().position(|i| i.id == id) else {
            return false;
        };
        let target = pos as isize + delta;
        if target < 0 || target >= self.items.len() as isize {
            return false;
        }
        self.items.swap(pos, target as usize);
        let _ = self.save_manifest();
        true
    }

    pub fn delete_item(&mut self, id: u64) -> bool {
        let Some(pos) = self.items.iter().position(|i| i.id == id) else {
            return false;
        };
        let removed = self.items.remove(pos);
        self.thumbnails.remove(id);
        let _ = fs::remove_file(&removed.file_path);
        let _ = self.save_manifest();
        true
    }

    pub fn clear(&mut self) {
        for item in self.items.drain(..) {
            let _ = fs::remove_file(&item.file_path);
        }
        self.thumbnails.clear();
        let _ = self.save_manifest();
    }

    pub fn new_session(&mut self) -> Result<(), String> {
        self.clear();
        self.next_id = 1;
        self.save_manifest()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_img(seed: u8, w: u32, h: u32) -> CapturedImage {
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for i in 0..(w * h) {
            bgra.push(seed.wrapping_add(i as u8));
            bgra.push(seed.wrapping_mul(2));
            bgra.push(seed.wrapping_add(50));
            bgra.push(255);
        }
        CapturedImage {
            width: w,
            height: h,
            bgra,
        }
    }

    fn temp_base(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ezsnip_test_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn chronological_order_and_exact_duplicate_detection() {
        let base = temp_base("dup");
        let mut col = SessionCollection::open_or_create(base.clone(), 8, 64, 64, None).unwrap();

        let img1 = sample_img(10, 4, 4);
        let img2 = sample_img(20, 4, 4);

        let r1 = col.add_capture(&img1, "10:00:01".into()).unwrap();
        assert_eq!(r1.item.duplicate_of, None);
        assert_eq!(r1.session_count, 1);

        let r2 = col.add_capture(&img2, "10:00:02".into()).unwrap();
        assert_eq!(r2.item.duplicate_of, None);
        assert_eq!(r2.session_count, 2);

        let r3 = col.add_capture(&img1, "10:00:03".into()).unwrap();
        assert_eq!(r3.item.duplicate_of, Some(r1.item.id));
        assert_eq!(r3.session_count, 3);
        assert_eq!(col.items()[0].id, 1);
        assert_eq!(col.items()[1].id, 2);
        assert_eq!(col.items()[2].id, 3);

        let loaded = col.load_full_image(r1.item.id).unwrap();
        assert_eq!(loaded.bgra, img1.bgra);

        drop(col);
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn session_persists_across_restarts_and_respects_retention_policy() {
        let base = temp_base("persist");
        {
            let mut col =
                SessionCollection::open_or_create(base.clone(), 8, 64, 64, Some(2)).unwrap();
            col.add_capture(&sample_img(1, 2, 2), "01".into()).unwrap();
            col.add_capture(&sample_img(2, 2, 2), "02".into()).unwrap();
            col.add_capture(&sample_img(3, 2, 2), "03".into()).unwrap();
            assert_eq!(col.len(), 2);
        }

        // Reopen without deleting on drop; items 2 and 3 must still be present
        let reopened = SessionCollection::open_or_create(base.clone(), 8, 64, 64, Some(2)).unwrap();
        assert_eq!(reopened.len(), 2);
        assert_eq!(reopened.items()[0].id, 2);
        assert_eq!(reopened.items()[1].id, 3);
        assert!(reopened.load_full_image(2).is_ok());

        drop(reopened);
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn reorder_delete_clear_and_new_session_cleanup() {
        let base = temp_base("ops");
        let mut col = SessionCollection::open_or_create(base.clone(), 8, 64, 64, None).unwrap();

        let a = col
            .add_capture(&sample_img(1, 2, 2), "01".into())
            .unwrap()
            .item;
        let b = col
            .add_capture(&sample_img(2, 2, 2), "02".into())
            .unwrap()
            .item;
        let c = col
            .add_capture(&sample_img(3, 2, 2), "03".into())
            .unwrap()
            .item;

        assert!(col.move_item(c.id, -1));
        assert_eq!(
            col.items().iter().map(|i| i.id).collect::<Vec<_>>(),
            vec![a.id, c.id, b.id]
        );

        assert!(col.delete_item(c.id));
        assert!(!c.file_path.exists());
        assert_eq!(col.len(), 2);

        col.new_session().unwrap();
        assert_eq!(col.len(), 0);
        assert!(!a.file_path.exists());
        assert!(!b.file_path.exists());

        drop(col);
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn bounded_thumbnail_cache_evicts_oldest() {
        let mut cache = ThumbnailCache::new(2);
        cache.insert(1, sample_img(1, 2, 2));
        cache.insert(2, sample_img(2, 2, 2));
        cache.insert(3, sample_img(3, 2, 2));

        assert_eq!(cache.len(), 2);
        assert!(cache.get(1).is_none());
        assert!(cache.get(2).is_some());
        assert!(cache.get(3).is_some());
    }

    #[test]
    fn set_max_items_prunes_history_without_touching_batches() {
        let root = temp_base("retention_iso");
        let hist_dir = root.join("sessions");
        let batch_dir = root.join("batches").join("active");
        fs::create_dir_all(&batch_dir).unwrap();
        let batch_file = batch_dir.join("batch_0001.png");
        fs::write(&batch_file, b"batch-png").unwrap();

        let mut col = SessionCollection::open_or_create(hist_dir, 8, 64, 64, None).unwrap();
        for i in 1..=4u8 {
            col.add_capture(&sample_img(i, 2, 2), format!("0{i}"))
                .unwrap();
        }
        assert_eq!(col.len(), 4);

        let pruned = col.set_max_items(Some(2));
        assert_eq!(pruned, 2);
        assert_eq!(col.len(), 2);
        assert_eq!(col.items()[0].id, 3);
        assert_eq!(col.items()[1].id, 4);
        assert!(batch_file.exists());

        let _ = fs::remove_dir_all(root);
    }
}
