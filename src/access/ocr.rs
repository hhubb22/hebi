use super::{AccessError, AccessLease, Operation, Protected, Session};

/// A half-open pixel rectangle in a particular page raster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub page: u64,
    pub raster: u64,
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

/// Tightly packed Gray8, tagged with the host's immutable raster identity.
pub struct GrayPage {
    pub page: u64,
    pub raster: u64,
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

/// Only an approved crop is sent to the executor. The raster handle identifies
/// the source transform and DPI retained by the host.
pub struct OcrInput {
    pub region: Region,
    pub pixels: Vec<u8>,
}

pub trait OfflineOcr {
    type Output;
    type Job: Future<Output = Result<Self::Output, AccessError>> + 'static;
    /// Submit locally with no external transfer or persistence. The future
    /// owns its inputs so that the host can revoke access while work runs.
    fn submit(&mut self, input: OcrInput) -> Self::Job;
}

impl AccessLease {
    /// The host selects missing-text regions. Only exact authorized regions
    /// are accepted. Consumers must still check the lease at index commit.
    pub fn recognize<O: OfflineOcr>(
        &self,
        session: &Session,
        now: u64,
        page: &Protected<GrayPage>,
        region: Region,
        executor: &mut O,
    ) -> Result<impl Future<Output = Result<Protected<O::Output>, AccessError>> + use<O>, AccessError>
    {
        self.validate(session, now, page, Operation::Ocr)?;
        if !self.grant.ocr_regions.contains(&region) {
            return Err(AccessError::Denied);
        }
        let page = &page.value;
        if region.page != page.page
            || region.raster != page.raster
            || region.width == 0
            || region.height == 0
            || region
                .x
                .checked_add(region.width)
                .is_none_or(|end| end > page.width)
            || region
                .y
                .checked_add(region.height)
                .is_none_or(|end| end > page.height)
            || page.width.checked_mul(page.height) != Some(page.pixels.len())
        {
            return Err(AccessError::InvalidRegion);
        }

        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(region.width * region.height)
            .map_err(|_| AccessError::OverBudget)?;
        for y in region.y..region.y + region.height {
            let start = y * page.width + region.x;
            pixels.extend_from_slice(&page.pixels[start..start + region.width]);
        }
        let scope = self.scope;
        let job = executor.submit(OcrInput { region, pixels });
        Ok(async move {
            let value = job.await?;
            Ok(Protected { scope, value })
        })
    }
}
