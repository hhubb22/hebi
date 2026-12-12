//! Single-owner navigation for one view. Serialize target changes, permission
//! checks and display acknowledgements on the host's presentation queue.
//! Positions are supplied in logical reading order, independent of gestures.

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

/// A process-local capability unique across views, retries and layout changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FrameId(u64);

impl FrameId {
    fn fresh() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(
            NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
                .expect("navigation IDs exhausted"),
        )
    }
}

/// A single outstanding pagination step, independent of the final destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoundaryId(FrameId);

/// One indivisible presentation. P can be a surface or a shared buffer lease.
pub struct Frame<L, P, G> {
    pub id: FrameId,
    pub position: L,
    pub pixels: P,
    pub geometry: G,
}

enum Pages<L> {
    Known(Arc<[L]>),
    Growing(Vec<L>),
}

impl<L> Pages<L> {
    fn positions(&self) -> &[L] {
        match self {
            Self::Known(pages) => pages,
            Self::Growing(pages) => pages,
        }
    }
}

enum Work<L, P, G> {
    Idle,
    Paginate(BoundaryId),
    Render(FrameId),
    Present(Frame<L, P, G>),
}

/// Bind a fresh view to each open instance and surface. Close it on revocation,
/// source change or teardown. A closed view cannot be reactivated.
pub struct View<L, P, G> {
    pages: Option<Pages<L>>,
    target: usize,
    work: Work<L, P, G>,
    displayed: Option<Frame<L, P, G>>,
    hits_suspended: bool,
}

impl<L, P, G> View<L, P, G> {
    /// The first page starts unconfirmed. An empty book has no render request.
    pub fn new(pages: impl Into<Arc<[L]>>) -> Self {
        Self::open(Pages::Known(pages.into()))
    }

    /// Begin with one position and discover subsequent page boundaries on demand.
    pub fn paginating(first: L) -> Self {
        Self::open(Pages::Growing(vec![first]))
    }

    fn open(pages: Pages<L>) -> Self {
        let mut view = Self {
            pages: Some(pages),
            target: 0,
            work: Work::Idle,
            displayed: None,
            hits_suspended: false,
        };
        view.redraw();
        view
    }

    /// The desired logical index, which may still be waiting for pagination.
    pub fn target_index(&self) -> Option<usize> {
        (!self.pages.as_ref()?.positions().is_empty()).then_some(self.target)
    }

    pub fn target(&self) -> Option<&L> {
        self.pages.as_ref()?.positions().get(self.target)
    }

    /// Current work to issue once, if the requested page is known.
    pub fn request(&self) -> Option<FrameId> {
        match self.work {
            Work::Render(id) => Some(id),
            _ => None,
        }
    }

    /// Return the stable request and the last known position to paginate from.
    pub fn boundary(&self) -> Option<(BoundaryId, &L)> {
        match self.work {
            Work::Paginate(id) => Some((id, self.pages.as_ref()?.positions().last()?)),
            _ => None,
        }
    }

    /// Supply one successor or signal end of book. Recheck boundary and request
    /// after acceptance: intermediate pages may be skipped entirely.
    pub fn resolve(&mut self, id: BoundaryId, next: Option<L>) -> bool {
        if !matches!(self.work, Work::Paginate(active) if active == id) {
            return false;
        }
        let Some(Pages::Growing(pages)) = &mut self.pages else {
            return false;
        };
        if let Some(position) = next {
            pages.push(position);
        } else {
            self.target = pages.len() - 1;
            self.pages = Some(Pages::Known(std::mem::take(pages).into()));
        }
        self.redraw();
        true
    }

    /// None means no new render was issued. Check boundary for outstanding steps.
    pub fn next_page(&mut self) -> Option<FrameId> {
        self.go_to(self.target.checked_add(1)?)
    }

    pub fn previous_page(&mut self) -> Option<FrameId> {
        self.go_to(self.target.checked_sub(1)?)
    }

    pub fn go_to(&mut self, index: usize) -> Option<FrameId> {
        if index == self.target {
            return None;
        }
        match self.pages.as_ref()? {
            Pages::Known(pages) if index >= pages.len() => return None,
            Pages::Growing(pages) if index >= pages.len() => {
                self.target = index;
                // More input changes the destination, not the next page break.
                if !matches!(self.work, Work::Paginate(_)) {
                    self.work = Work::Paginate(BoundaryId(FrameId::fresh()));
                }
                return None;
            }
            _ => {}
        }
        self.target = index;
        self.redraw()
    }

    /// Retry or invalidate the layout at the same logical position. An obsolete
    /// submission can no longer be acknowledged, even for the same position.
    pub fn redraw(&mut self) -> Option<FrameId> {
        self.target_index()?;
        self.work = if self.target().is_some() {
            Work::Render(FrameId::fresh())
        } else {
            Work::Paginate(BoundaryId(FrameId::fresh()))
        };
        self.request()
    }

    /// Accept a render once. Only the view chooses the associated position.
    pub fn submit(&mut self, id: FrameId, pixels: P, geometry: G) -> bool
    where
        L: Clone,
    {
        if self.request() != Some(id) {
            return false;
        }
        self.work = Work::Present(Frame {
            id,
            position: self.target().expect("render with a known target").clone(),
            pixels,
            geometry,
        });
        true
    }

    /// Inspect the currently eligible submission immediately before presentation.
    pub fn pending(&self) -> Option<&Frame<L, P, G>> {
        match &self.work {
            Work::Present(frame) => Some(frame),
            _ => None,
        }
    }

    /// Commit logical progress, pixels and hit geometry together on display success.
    pub fn confirm(&mut self, id: FrameId) -> bool {
        if self.pending().is_none_or(|frame| frame.id != id) {
            return false;
        }
        let Work::Present(frame) = std::mem::replace(&mut self.work, Work::Idle) else {
            unreachable!()
        };
        self.displayed = Some(frame);
        self.hits_suspended = false;
        true
    }

    /// Last committed reading position, retained across retries and lost receipts.
    pub fn displayed(&self) -> Option<&Frame<L, P, G>> {
        self.displayed.as_ref()
    }

    /// Call when the physical panel is unknown or actually showed a superseded
    /// frame. A duplicate callback alone is not evidence of a physical change.
    pub fn suspend_hits(&mut self) {
        self.hits_suspended = true;
    }

    pub fn hit_geometry(&self) -> Option<&G> {
        if self.hits_suspended {
            None
        } else {
            Some(&self.displayed()?.geometry)
        }
    }

    pub fn close(&mut self) {
        self.pages = None;
        self.work = Work::Idle;
        self.displayed = None;
    }
}
