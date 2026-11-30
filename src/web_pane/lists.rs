//! A web pane's list surface: the shared memory the content process
//! writes its display lists and glyphs into.  Two list buffers, so it
//! can write one while the other is shown, and the pane's two glyph
//! atlases.  The memory is made here and sent with the `SURFACE`; the
//! content process may write any of it at any time, so nothing is read
//! from it in place but a list's length and generation, and the list
//! itself is copied before it is checked.

use std::os::fd::AsFd;

use madcawl_wire::atlas;
use madcawl_wire::display_list::ListSurface;
use madcawl_wire::dlist;
use madcawl_wire::os::{self, Mapping};

use super::frames::Commits;
use super::link::{failed, End, Link};

/// Each list buffer's size.  Only the pages a list is written into are
/// ever touched, and only its header and entries are copied.
pub const LIST_BYTES: u64 = 16 << 20;
/// Each atlas: a page side and pages, 8 MiB of glyphs, both atlases a
/// quarter of the pane's cap.
pub const ATLAS_SIDE: u32 = 2048;
pub const ATLAS_PAGES: u32 = 2;

/// Where a list header keeps its body's length and its generation.
const BODY_AT: usize = 16;
const GENERATION_AT: usize = 32;

pub(super) struct ListLive {
    pub(super) commits: Commits,
    lists: Vec<Mapping>,
    atlases: Vec<Mapping>,
}

/// Make a list surface for a view of `px` device pixels and send it.
pub(super) fn attach(ch: &mut Link, px: (u32, u32), scale: u32, epoch: u64) -> Result<ListLive, End> {
    let mut fds = Vec::new();
    let mut lists = Vec::new();
    for _ in 0..madcawl_wire::display::MAX_BUFFERS {
        let fd = os::shm_create(LIST_BYTES).map_err(|e| failed("no shared memory", e))?;
        lists.push(Mapping::map(fd.as_fd(), LIST_BYTES).map_err(|e| failed("no shared memory", e))?);
        fds.push(fd);
    }
    let head = atlas::Header::new(ATLAS_SIDE, ATLAS_PAGES);
    let mut atlases = Vec::new();
    for _ in 0..atlas::PER_PANE {
        let fd = os::shm_create(head.size).map_err(|e| failed("no shared memory", e))?;
        let mut m = Mapping::map(fd.as_fd(), head.size).map_err(|e| failed("no shared memory", e))?;
        head.write(m.bytes_mut());
        atlases.push(m);
        fds.push(fd);
    }
    let surface = ListSurface {
        epoch,
        scale,
        width: px.0,
        height: px.1,
        lists: vec![LIST_BYTES; lists.len()],
        atlases: [head.size; atlas::PER_PANE as usize],
    };
    let borrowed: Vec<_> = fds.iter().map(|f| f.as_fd()).collect();
    ch.send(&surface.frame(), &borrowed)?;
    Ok(ListLive { commits: Commits::new(surface), lists, atlases })
}

/// A field of the header at the start of `m`, read once from memory the
/// content process may be writing.
fn field<const N: usize>(m: &Mapping, at: usize) -> [u8; N] {
    // SAFETY: every list buffer is far longer than a header
    unsafe { std::ptr::read_volatile(m.as_ptr().add(at).cast::<[u8; N]>()) }
}

impl ListLive {
    /// Judge frame `f` of the content process against this surface.
    pub(super) fn judge(&mut self, f: &madcawl_wire::Frame) -> super::frames::Verdict {
        let lists = &self.lists;
        self.commits.take(f, |i| lists.get(i).map_or(0, |m| u64::from_le_bytes(field(m, GENERATION_AT))))
    }

    #[cfg(test)]
    fn generation(&self, i: usize) -> u64 {
        self.lists.get(i).map_or(0, |m| u64::from_le_bytes(field(m, GENERATION_AT)))
    }

    /// List buffer `i`'s header and entries as the header states their
    /// length, at most the buffer; the compositor copies them and checks
    /// the copy.
    pub(super) fn list(&self, i: usize) -> &[u8] {
        let m = &self.lists[i];
        let body = u32::from_le_bytes(field(m, BODY_AT)) as usize;
        &m.bytes()[..(dlist::HEADER_LEN + body).min(m.len())]
    }

    /// Atlas `i`'s memory, which stays mapped as long as `self`.
    pub(super) fn atlas(&self, i: usize) -> (*const u8, usize) {
        (self.atlases[i].as_ptr(), self.atlases[i].len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    #[test]
    fn web_pane_a_list_surface_made_here_is_one_the_content_process_takes() {
        let (a, b) = UnixStream::pair().unwrap();
        let mut link = Link::new(a).ok().unwrap();
        let live = attach(&mut link, (640, 400), 200, 3).ok().unwrap();
        let mut back = Link::new(b).ok().unwrap();
        while back.fds.len() < 4 {
            back.fill().ok().unwrap();
        }
        let f = back.ready().ok().unwrap().unwrap();
        let s = ListSurface::from_frame(&f, back.fds.len()).unwrap();
        assert_eq!(&s, live.commits.surface());
        for (fd, bytes) in back.fds.iter().skip(2).zip(s.atlases) {
            let m = Mapping::map(fd.as_fd(), bytes).unwrap();
            assert_eq!(atlas::Header::read(m.bytes(), bytes).unwrap().size, bytes);
        }
        // what the content process writes is what is read back, bounded by the buffer
        let mut m = Mapping::map(back.fds[1].as_fd(), LIST_BYTES).unwrap();
        m.bytes_mut()[GENERATION_AT..GENERATION_AT + 8].copy_from_slice(&9u64.to_le_bytes());
        m.bytes_mut()[BODY_AT..BODY_AT + 4].copy_from_slice(&100u32.to_le_bytes());
        assert_eq!((live.generation(1), live.list(1).len()), (9, 164));
        m.bytes_mut()[BODY_AT..BODY_AT + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(live.list(1).len(), LIST_BYTES as usize);
        assert_eq!(live.generation(7), 0);
    }
}
