//! Paged read-only file cache for ESM/ESP plugins on targets without virtual memory mmap.
//!
//! Keeps a fixed-size slab of 64 KiB pages (16 MiB total across 16 shards) so loading
//! ~300 MiB of game masters does not pin them on the Switch's 4 GB heap.

use crate::raw::EsmError;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

const PAGE_SHIFT: u32 = 16;
const PAGE_SIZE: usize = 1 << PAGE_SHIFT; // 64 KiB
const NUM_SHARDS: usize = 16;
const WAYS_PER_SHARD: usize = 16; // 16 * 16 * 64 KiB = 16 MiB
const BYPASS_THRESHOLD: usize = 256 * 1024;

static NEXT_FILE_ID: AtomicU32 = AtomicU32::new(1);

#[derive(Clone, Copy)]
struct SlotMeta {
    file_id: u32,
    page_idx: u32,
    valid_len: u32,
    last_use: u64,
}

impl SlotMeta {
    const EMPTY: Self = Self {
        file_id: 0,
        page_idx: 0,
        valid_len: 0,
        last_use: 0,
    };
}

struct Shard {
    meta: [SlotMeta; WAYS_PER_SHARD],
    clock: u64,
    slab: Option<Box<[u8]>>,
}

impl Shard {
    fn new() -> Self {
        Self {
            meta: [SlotMeta::EMPTY; WAYS_PER_SHARD],
            clock: 0,
            slab: None,
        }
    }

    fn ensure_slab(&mut self) -> &mut [u8] {
        self.slab
            .get_or_insert_with(|| vec![0u8; WAYS_PER_SHARD * PAGE_SIZE].into_boxed_slice())
    }

    fn copy_hit(&mut self, file_id: u32, page_idx: u32, page_off: usize, dst: &mut [u8]) -> Option<usize> {
        for i in 0..WAYS_PER_SHARD {
            let m = &mut self.meta[i];
            if m.file_id == file_id && m.page_idx == page_idx {
                self.clock += 1;
                m.last_use = self.clock;
                let avail = (m.valid_len as usize).saturating_sub(page_off);
                let n = dst.len().min(avail);
                let slab = self.slab.as_ref().expect("populated slot must have slab");
                let base = i * PAGE_SIZE + page_off;
                dst[..n].copy_from_slice(&slab[base..base + n]);
                return Some(n);
            }
        }
        None
    }

    fn insert(&mut self, file_id: u32, page_idx: u32, data: &[u8]) -> bool {
        // Check if another thread inserted the same page while we read from disk.
        for i in 0..WAYS_PER_SHARD {
            let m = &mut self.meta[i];
            if m.file_id == file_id && m.page_idx == page_idx {
                self.clock += 1;
                m.last_use = self.clock;
                return false;
            }
        }
        let mut victim = 0usize;
        let mut oldest = u64::MAX;
        for i in 0..WAYS_PER_SHARD {
            if self.meta[i].file_id == 0 {
                victim = i;
                break;
            }
            if self.meta[i].last_use < oldest {
                oldest = self.meta[i].last_use;
                victim = i;
            }
        }
        let evicted = self.meta[victim].file_id != 0;
        self.clock += 1;
        let clock = self.clock;
        let slab = self.ensure_slab();
        let base = victim * PAGE_SIZE;
        slab[base..base + data.len()].copy_from_slice(data);
        self.meta[victim] = SlotMeta {
            file_id,
            page_idx,
            valid_len: data.len() as u32,
            last_use: clock,
        };
        evicted
    }
}

pub struct PageCache {
    shards: [Mutex<Shard>; NUM_SHARDS],
    hits: AtomicU64,
    misses: AtomicU64,
    evicts: AtomicU64,
    bytes_read: AtomicU64,
}

impl PageCache {
    pub fn global() -> &'static PageCache {
        static CACHE: OnceLock<PageCache> = OnceLock::new();
        CACHE.get_or_init(|| PageCache {
            shards: std::array::from_fn(|_| Mutex::new(Shard::new())),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            evicts: AtomicU64::new(0),
            bytes_read: AtomicU64::new(0),
        })
    }

    #[inline]
    fn shard_index(file_id: u32, page_idx: u32) -> usize {
        ((file_id.wrapping_mul(0x9E37_79B1)) ^ page_idx) as usize & (NUM_SHARDS - 1)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PageCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evicts: u64,
    pub bytes_read: u64,
    pub slab_bytes: u64,
}

pub fn page_cache_stats() -> PageCacheStats {
    let c = PageCache::global();
    let mut slab_bytes = 0u64;
    for s in &c.shards {
        if let Ok(g) = s.lock() {
            if let Some(ref b) = g.slab {
                slab_bytes += b.len() as u64;
            }
        }
    }
    PageCacheStats {
        hits: c.hits.load(Ordering::Relaxed),
        misses: c.misses.load(Ordering::Relaxed),
        evicts: c.evicts.load(Ordering::Relaxed),
        bytes_read: c.bytes_read.load(Ordering::Relaxed),
        slab_bytes,
    }
}

struct FileReader {
    file: File,
    pos: u64,
    page_buf: Box<[u8]>,
}

pub struct PagedFile {
    id: u32,
    len: u64,
    reader: Mutex<FileReader>,
}

impl std::fmt::Debug for PagedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PagedFile")
            .field("id", &self.id)
            .field("len", &self.len)
            .finish()
    }
}

impl PagedFile {
    pub fn open(path: &Path) -> Result<Arc<PagedFile>, EsmError> {
        let file = File::open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a regular file").into());
        }
        let len = meta.len();
        let id = NEXT_FILE_ID.fetch_add(1, Ordering::Relaxed);
        Ok(Arc::new(PagedFile {
            id,
            len,
            reader: Mutex::new(FileReader {
                file,
                pos: 0,
                page_buf: vec![0u8; PAGE_SIZE].into_boxed_slice(),
            }),
        }))
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    fn read_disk(&self, offset: u64, buf: &mut [u8]) -> Result<usize, EsmError> {
        let mut r = self.reader.lock().unwrap_or_else(|e| e.into_inner());
        if r.pos != offset {
            r.file.seek(SeekFrom::Start(offset))?;
            r.pos = offset;
        }
        let mut filled = 0usize;
        while filled < buf.len() {
            match r.file.read(&mut buf[filled..]) {
                Ok(0) => break,
                Ok(n) => {
                    filled += n;
                    r.pos += n as u64;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => {
                    r.pos = u64::MAX;
                    return Err(e.into());
                }
            }
        }
        Ok(filled)
    }

    pub fn read_into(&self, offset: u64, dst: &mut [u8]) -> Result<(), EsmError> {
        if dst.is_empty() {
            return Ok(());
        }
        let end = offset
            .checked_add(dst.len() as u64)
            .filter(|&e| e <= self.len)
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    format!("paged read {offset}..+{} past EOF {}", dst.len(), self.len),
                )
            })?;

        let cache = PageCache::global();
        if dst.len() > BYPASS_THRESHOLD {
            let n = self.read_disk(offset, dst)?;
            cache.bytes_read.fetch_add(n as u64, Ordering::Relaxed);
            if n < dst.len() {
                return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "short paged read").into());
            }
            return Ok(());
        }

        let mut cur = offset;
        let mut dst_off = 0usize;
        while cur < end {
            let page_idx = (cur >> PAGE_SHIFT) as u32;
            let page_off = (cur as usize) & (PAGE_SIZE - 1);
            let want = (PAGE_SIZE - page_off).min((end - cur) as usize);
            let shard_idx = PageCache::shard_index(self.id, page_idx);

            {
                let mut shard = cache.shards[shard_idx].lock().unwrap_or_else(|e| e.into_inner());
                if let Some(n) = shard.copy_hit(self.id, page_idx, page_off, &mut dst[dst_off..dst_off + want]) {
                    if n == want {
                        cache.hits.fetch_add(1, Ordering::Relaxed);
                        cur += want as u64;
                        dst_off += want;
                        continue;
                    }
                }
            }

            // Cache miss: read full page using per-file scratch buffer (lock order: reader -> shard).
            let page_start = (page_idx as u64) << PAGE_SHIFT;
            let page_want = PAGE_SIZE.min((self.len - page_start) as usize);
            let mut r = self.reader.lock().unwrap_or_else(|e| e.into_inner());
            let FileReader { file, pos, page_buf } = &mut *r;
            if *pos != page_start {
                file.seek(SeekFrom::Start(page_start))?;
                *pos = page_start;
            }
            let mut got = 0usize;
            while got < page_want {
                match file.read(&mut page_buf[got..page_want]) {
                    Ok(0) => break,
                    Ok(n) => {
                        got += n;
                        *pos += n as u64;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => {
                        *pos = u64::MAX;
                        return Err(e.into());
                    }
                }
            }
            cache.misses.fetch_add(1, Ordering::Relaxed);
            cache.bytes_read.fetch_add(got as u64, Ordering::Relaxed);
            if page_off + want > got {
                return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "short page fill").into());
            }
            dst[dst_off..dst_off + want].copy_from_slice(&page_buf[page_off..page_off + want]);
            {
                let mut shard = cache.shards[shard_idx].lock().unwrap_or_else(|e| e.into_inner());
                if shard.insert(self.id, page_idx, &page_buf[..got]) {
                    cache.evicts.fetch_add(1, Ordering::Relaxed);
                }
            }
            drop(r);
            cur += want as u64;
            dst_off += want;
        }
        Ok(())
    }

    pub fn read_range(&self, offset: u64, len: usize) -> Result<Vec<u8>, EsmError> {
        let mut buf = vec![0u8; len];
        self.read_into(offset, &mut buf)?;
        Ok(buf)
    }
}
