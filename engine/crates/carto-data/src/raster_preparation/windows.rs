use super::*;
use std::collections::VecDeque;

type Samples = [f64; MAX_BANDS];
struct Block {
    x: u32,
    y: u32,
    width: u32,
    pixels: Vec<Samples>,
    valid: Vec<bool>,
}

pub(super) struct Windows<'a> {
    ds: &'a Dataset,
    input: &'a RasterSourceFacts,
    bands: &'a [u32],
    sampling: Option<RasterSampling>,
    cache: VecDeque<Block>,
}
impl<'a> Windows<'a> {
    pub(super) fn new(
        ds: &'a Dataset,
        input: &'a RasterSourceFacts,
        request: &'a RasterRequest,
    ) -> Self {
        Self::for_bands(ds, input, &request.bands, request.resampling)
    }
    pub(super) fn for_bands(
        ds: &'a Dataset,
        input: &'a RasterSourceFacts,
        bands: &'a [u32],
        sampling: Option<RasterSampling>,
    ) -> Self {
        Self {
            ds,
            input,
            bands,
            sampling,
            cache: VecDeque::new(),
        }
    }
    fn read(&self, x: u32, y: u32) -> Result<Block> {
        let width = (self.input.size[0] - x).min(TILE);
        let height = (self.input.size[1] - y).min(TILE);
        let offset = (x as isize, y as isize);
        let shape = (width as usize, height as usize);
        let n = (width * height) as usize;
        let mut pixels = vec![[0.; MAX_BANDS]; n];
        let mut valid = vec![true; n];
        for (i, &band) in self.bands.iter().enumerate() {
            let b = self.ds.rasterband(band as usize)?;
            let values = b.read_as::<f64>(offset, shape, shape, None)?;
            let nodata = b.no_data_value();
            for (k, &v) in values.data().iter().enumerate() {
                valid[k] &= v.is_finite() && Some(v) != nodata;
                pixels[k][i] = v;
            }
            if self.input.bands[band as usize - 1].masked {
                let mask = b
                    .open_mask_band()?
                    .read_as::<u8>(offset, shape, shape, None)?;
                for (flag, &v) in valid.iter_mut().zip(mask.data()) {
                    *flag &= v != 0;
                }
            }
        }
        if let Some(alpha) = self.input.bands.iter().find(|b| b.alpha) {
            let values = self
                .ds
                .rasterband(alpha.band as usize)?
                .read_as::<f64>(offset, shape, shape, None)?;
            for (flag, &v) in valid.iter_mut().zip(values.data()) {
                *flag &= v.is_finite() && v > 0.;
            }
        }
        Ok(Block {
            x,
            y,
            width,
            pixels,
            valid,
        })
    }
    pub(super) fn pixel(&mut self, x: i64, y: i64) -> Result<Option<Samples>> {
        if x < 0
            || y < 0
            || x >= i64::from(self.input.size[0])
            || y >= i64::from(self.input.size[1])
        {
            return Ok(None);
        }
        let (x, y) = (x as u32, y as u32);
        let (bx, by) = (x / TILE * TILE, y / TILE * TILE);
        let idx = if let Some(i) = self.cache.iter().position(|b| b.x == bx && b.y == by) {
            i
        } else {
            if self.cache.len() == 8 {
                self.cache.pop_back();
            }
            self.cache.push_front(self.read(bx, by)?);
            0
        };
        let b = &self.cache[idx];
        let i = ((y - by) * b.width + x - bx) as usize;
        Ok(b.valid[i].then_some(b.pixels[i]))
    }
    pub(super) fn sample(&mut self, [x, y]: [f64; 2]) -> Result<Option<Samples>> {
        if !(0.0..f64::from(self.input.size[0])).contains(&x)
            || !(0.0..f64::from(self.input.size[1])).contains(&y)
        {
            return Ok(None);
        }
        if self.sampling != Some(RasterSampling::Bilinear) {
            return self.pixel(x.floor() as i64, y.floor() as i64);
        }
        // Cell-centred interpolation. Omit invalid neighbours and normalise
        // the same surviving weights for every band, also at outer edges.
        let (x, y) = (x - 0.5, y - 0.5);
        let (sx, sy) = (x - x.floor(), y - y.floor());
        let (x, y) = (x.floor() as i64, y.floor() as i64);
        let mut value = [0.; MAX_BANDS];
        let mut total = 0.;
        for (dx, wx) in [(0, 1. - sx), (1, sx)] {
            for (dy, wy) in [(0, 1. - sy), (1, sy)] {
                let w = wx * wy;
                if w > 0.
                    && let Some(pixel) = self.pixel(x + dx, y + dy)?
                {
                    total += w;
                    for (v, p) in value.iter_mut().zip(pixel) {
                        *v += w * p;
                    }
                }
            }
        }
        Ok((total > 0.).then(|| value.map(|v| v / total)))
    }
}

pub(super) fn crossings(ring: &[[f64; 2]], y: f64) -> Vec<f64> {
    let mut hits = vec![];
    for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
        if (a[1] > y) != (b[1] > y) {
            hits.push(a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]));
        }
    }
    hits.sort_unstable_by(f64::total_cmp);
    hits
}
