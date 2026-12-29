// The Bureau of Meteorology's radar pictures, turned into map tiles.
//
// The Bureau publishes one picture per radar every five minutes on its
// public file server, `IDR<number><range>.T.<time>.png`: 512 by 512 pixels
// with the radar in the middle, rain in fifteen colors, transparent where it
// is dry. Range 2 is the 256 km picture (1 km per pixel), range 1 the 512 km
// one (2 km per pixel). About two hours of them are kept.
//
// Measured 2026-12-25 on all 68 radars, from their files and the Bureau's
// own overlays:
//   - The projection is gnomonic, centered on the radar, on a sphere of
//     6371 km. The radar stands in the middle of pixel (255, 255).
//   - Every radar scans at the same minutes. The 256 km pictures carry
//     :04, :09, :14 and so on in their names and in their text line; the
//     512 km ones carry :01, :06, :11 in the name, two minutes past the
//     time they print.
//   - The top 16 rows are the Bureau's strip and the lowest 16 its text
//     line. They hide what lies under them, so no rain is read there: the
//     next radar draws that part.
//
// A frame of the loop is a moment every ten minutes, like the other
// animated sources have, so the loop plays evenly and costs half of what
// five minute steps would. Each radar gives the frame its newest scan of
// those ten minutes. The frame's id names all of them, so a frame is the
// same picture for as long as it exists, also after a restart.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use crate::radar_catalog::bom::{distance_km, Radar, RADARS};

/// Where the pictures are.
pub const FOLDER: &str = "/anon/gen/radar";

const EARTH_KM: f64 = 6371.0;
/// Pixels along each side of a picture.
const SIDE: usize = 512;
/// The radar's place, counted from the picture's upper left edge.
const MIDDLE: f64 = 255.5;
/// The rows between the strip and the text line.
const RAIN_ROWS: Range<usize> = 16..496;

const STEP_S: i64 = 600;
/// The files are kept for two hours. One step less, so that the oldest one
/// can still be fetched when a map asks for it.
const STEPS: usize = 11;
/// After this long a step no longer waits for a radar that is late.
const LATE_S: i64 = 300;
/// A radar whose newest picture is older than this is out of order.
const SILENT_S: i64 = 1800;
/// How far around the home pictures are looked for: a 256 km picture from
/// there still reaches what the map shows when it opens.
const NEAR_KM: f64 = 500.0;
const CANDIDATES: usize = 8;
/// 256 km pictures in one frame.
const RADARS_PER_FRAME: usize = 4;
/// Two radars this close see the same sky.
const TWINS_KM: f64 = 60.0;

// ---- Frames ----------------------------------------------------------------

/// One picture of a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Part {
    radar: &'static Radar,
    /// The 512 km picture, for where no 256 km one reaches.
    wide: bool,
    /// Whole minutes between the scan and the frame's time, 0 to 9.
    age: u8,
}

impl Part {
    /// The number in the picture's file name.
    pub fn product(&self) -> u32 {
        u32::from(self.radar.number) * 10 + if self.wide { 1 } else { 2 }
    }

    fn km_per_pixel(&self) -> f64 {
        if self.wide {
            2.0
        } else {
            1.0
        }
    }

    fn reach_km(&self) -> f64 {
        256.0 * self.km_per_pixel()
    }
}

/// One moment of the loop: its time and its pictures, 256 km ones first.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub time: i64,
    pub parts: Vec<Part>,
}

impl Step {
    /// `<time>-<product>x<age>-...`
    pub fn id(&self) -> String {
        let parts = self.parts.iter();
        let parts = parts.map(|p| format!("-{}x{}", p.product(), p.age));
        format!("{}{}", self.time, parts.collect::<String>())
    }

    pub fn parse(id: &str) -> Option<Self> {
        let mut parts = id.split('-');
        let time = parts.next()?.parse().ok()?;
        let parts = parts
            .map(|part| {
                let (product, age) = part.split_once('x')?;
                let (radar, wide) = by_product(product.parse().ok()?)?;
                let age = age.parse::<u8>().ok().filter(|age| *age < 10)?;
                Some(Part { radar, wide, age })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self { time, parts })
    }

    /// The name of one of its pictures on the Bureau's server.
    pub fn file(&self, product: u32) -> Option<String> {
        let part = self.parts.iter().find(|p| p.product() == product)?;
        let named = self.time - i64::from(part.age) * 60 + scan_to_name(part.wide);
        let named = chrono::DateTime::from_timestamp(named, 0)?;
        Some(format!(
            "IDR{product:03}.T.{}.png",
            named.format("%Y%m%d%H%M")
        ))
    }
}

/// Seconds from a scan to the time in the picture's name.
fn scan_to_name(wide: bool) -> i64 {
    if wide {
        120
    } else {
        0
    }
}

fn by_product(product: u32) -> Option<(&'static Radar, bool)> {
    let wide = match product % 10 {
        1 => true,
        2 => false,
        _ => return None,
    };
    let radar = RADARS
        .iter()
        .find(|r| u32::from(r.number) == product / 10)?;
    Some((radar, wide))
}

/// The radars around a home, nearest first.
pub fn near(lat: f64, lon: f64) -> Vec<&'static Radar> {
    let mut near: Vec<(f64, &Radar)> = RADARS
        .iter()
        .map(|radar| (distance_km(lat, lon, radar), radar))
        .filter(|(km, _)| *km <= NEAR_KM)
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.truncate(CANDIDATES);
    near.into_iter().map(|(_, radar)| radar).collect()
}

/// One listing for exactly these radars; the folder holds ten thousand
/// files.
pub fn pattern(radars: &[&'static Radar]) -> String {
    let products: Vec<String> = radars
        .iter()
        .flat_map(|r| [2, 1].map(|range| format!("{:03}", r.number * 10 + range)))
        .collect();
    format!("IDR{{{}}}.T.*", products.join(","))
}

/// A picture's product and the time of its scan.
fn read_name(name: &str) -> Option<(u32, i64)> {
    // Some servers answer a pattern with the whole path.
    let name = name.rsplit('/').next()?;
    let (product, time) = name.strip_prefix("IDR")?.split_once(".T.")?;
    let product: u32 = product.parse().ok()?;
    let time = time.strip_suffix(".png").filter(|t| t.len() == 12)?;
    let time = chrono::NaiveDateTime::parse_from_str(time, "%Y%m%d%H%M").ok()?;
    let (_, wide) = by_product(product)?;
    Some((product, time.and_utc().timestamp() - scan_to_name(wide)))
}

/// The loop, oldest step first, from the names on the server. Empty when no
/// radar near the home has sent a picture lately.
pub fn steps(names: &[String], near: &[&'static Radar], now: i64) -> Vec<Step> {
    let mut scans: HashMap<u32, Vec<i64>> = HashMap::new();
    for (product, scan) in names.iter().filter_map(|name| read_name(name)) {
        // A clock that is wrong must not make a frame of its own.
        if (now - 3 * 3600..=now + LATE_S).contains(&scan) {
            scans.entry(product).or_default().push(scan);
        }
    }
    let newest = now.div_euclid(STEP_S) * STEP_S;
    let times: Vec<i64> = (0..=STEPS as i64).map(|n| newest - n * STEP_S).collect();
    let part = |radar: &'static Radar, wide: bool, time: i64| -> Option<Part> {
        let mut part = Part {
            radar,
            wide,
            age: 0,
        };
        let seen = scans.get(&part.product())?.iter();
        let scan = seen
            .filter(|s| (time - STEP_S + 1..=time).contains(*s))
            .max()?;
        part.age = ((time - scan) / 60) as u8;
        Some(part)
    };
    let alive = |radar: &'static Radar, wide: bool, at_least: usize| {
        let probe = Part {
            radar,
            wide,
            age: 0,
        };
        let recent = scans
            .get(&probe.product())
            .is_some_and(|s| s.iter().any(|s| now - s < SILENT_S));
        recent
            && times
                .iter()
                .filter(|t| part(radar, wide, **t).is_some())
                .count()
                >= at_least
    };

    // The nearest radars that report. One that has only just come back joins
    // the loop when it can fill half of it, unless there is no other.
    let mut chosen: Vec<&'static Radar> = Vec::new();
    for at_least in [STEPS / 2, 1] {
        if !chosen.is_empty() {
            break;
        }
        for &radar in near {
            let twin = chosen
                .iter()
                .any(|c| distance_km(c.lat, c.lon, radar) < TWINS_KM);
            if chosen.len() < RADARS_PER_FRAME && !twin && alive(radar, false, at_least) {
                chosen.push(radar);
            }
        }
    }
    let wide = chosen.iter().copied().find(|&r| alive(r, true, 1));

    let mut steps: Vec<Step> = times
        .iter()
        .filter_map(|&time| {
            let fine = chosen.iter().map(|&r| part(r, false, time));
            let all: Vec<Option<Part>> = fine.chain(wide.map(|r| part(r, true, time))).collect();
            // The newest step waits for its last scans, or for a radar that
            // is late, but not for one that stays silent.
            let whole = all
                .iter()
                .all(|p| p.is_some_and(|p| i64::from(p.age) * 60 < LATE_S));
            let parts: Vec<Part> = all.into_iter().flatten().collect();
            let due = whole || now >= time + LATE_S;
            (due && parts.iter().any(|p| !p.wide)).then_some(Step { time, parts })
        })
        .take(STEPS)
        .collect();
    steps.reverse();
    steps
}

// ---- Rain ------------------------------------------------------------------

/// The Bureau's fifteen steps of rain, light to heavy, and the color each
/// one has on our map: RainViewer's for the same rain, so the legend under
/// the map stays true. The Bureau's own legend says only light to heavy; the
/// rates commonly given for its steps are 0.2, 0.5, 1.5, 2.5, 4, 6, 10, 15,
/// 20, 35, 50, 80, 120, 200 and 360 mm/h and up. RainViewer's table speaks
/// dBZ, and 200 R^1.6 leads from one to the other.
const RAIN: [([u8; 3], [u8; 4]); 15] = [
    ([245, 245, 255], [0xd6, 0xc8, 0x8f, 0xaa]), // 12 dBZ
    ([180, 180, 255], [0x36, 0xba, 0xe5, 0xff]), // 18
    ([120, 120, 255], [0x00, 0x70, 0xa3, 0xff]), // 26
    ([20, 20, 255], [0x00, 0x5b, 0x8e, 0xff]),   // 29
    ([0, 216, 195], [0x00, 0x4a, 0x70, 0xff]),   // 33
    ([0, 150, 144], [0xff, 0xee, 0x00, 0xff]),   // 35
    ([0, 102, 102], [0xff, 0xb7, 0x00, 0xff]),   // 39
    ([255, 255, 0], [0xff, 0x95, 0x00, 0xff]),   // 42
    ([255, 200, 0], [0xff, 0x81, 0x00, 0xff]),   // 44
    ([255, 150, 0], [0xd9, 0x1b, 0x00, 0xff]),   // 48
    ([255, 100, 0], [0xc1, 0x00, 0x00, 0xff]),   // 50
    ([255, 0, 0], [0x5d, 0x00, 0x00, 0xff]),     // 54
    ([200, 0, 0], [0xff, 0x9f, 0xff, 0xff]),     // 56
    ([120, 0, 0], [0xff, 0x77, 0xff, 0xff]),     // 60
    ([40, 0, 0], [0xff, 0x4e, 0xff, 0xff]),      // 64
];

/// One radar's picture as steps of rain: 0 is dry, 1 to 15 as in `RAIN`.
pub struct Sweep(Vec<u8>);

/// Read a picture. Any color but the fifteen is no rain. None for anything
/// that is not a picture of the right size.
pub fn decode(png: &[u8]) -> Option<Sweep> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().ok()?;
    if reader.info().size() != (SIDE as u32, SIDE as u32) {
        return None;
    }
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut pixels).ok()?;
    let samples = match (frame.color_type, frame.bit_depth) {
        (png::ColorType::Rgb, png::BitDepth::Eight) => 3,
        (png::ColorType::Rgba, png::BitDepth::Eight) => 4,
        _ => return None,
    };
    let steps = pixels.chunks_exact(samples).map(|pixel| {
        if pixel.get(3).is_some_and(|alpha| *alpha == 0) {
            return 0;
        }
        RAIN.iter()
            .position(|(bureau, _)| bureau[..] == pixel[..3])
            .map_or(0, |n| n as u8 + 1)
    });
    Some(Sweep(steps.collect())).filter(|sweep| sweep.0.len() == SIDE * SIDE)
}

impl Sweep {
    fn at(&self, column: i64, row: i64) -> f64 {
        let column = column.clamp(0, SIDE as i64 - 1) as usize;
        let row = row.clamp(RAIN_ROWS.start as i64, RAIN_ROWS.end as i64 - 1) as usize;
        f64::from(self.0[row * SIDE + column])
    }

    /// The rain at a place of the picture: between the pixels around it, or
    /// the mean of the `across` pixels a coarser map pixel stands for.
    fn read(&self, x: f64, y: f64, across: f64) -> u8 {
        let step = if across < 1.5 {
            let (x, y) = (x - 0.5, y - 0.5);
            let (left, top) = (x.floor(), y.floor());
            let (dx, dy) = (x - left, y - top);
            let (left, top) = (left as i64, top as i64);
            let upper = self.at(left, top) * (1.0 - dx) + self.at(left + 1, top) * dx;
            let lower = self.at(left, top + 1) * (1.0 - dx) + self.at(left + 1, top + 1) * dx;
            upper * (1.0 - dy) + lower * dy
        } else {
            let n = (across.round() as i32).min(4);
            let mut sum = 0.0;
            for i in 0..n * n {
                let place = |k: i32| (f64::from(k) + 0.5) / f64::from(n) - 0.5;
                let (dx, dy) = (place(i % n) * across, place(i / n) * across);
                sum += self.at((x + dx).floor() as i64, (y + dy).floor() as i64);
            }
            sum / f64::from(n * n)
        };
        step.round() as u8
    }
}

// ---- Tiles -----------------------------------------------------------------

/// A map tile: web mercator, `size` pixels along each side.
#[derive(Debug, Clone, Copy)]
pub struct View {
    size: usize,
    /// Pixels around the world at this zoom.
    world: f64,
    left: f64,
    top: f64,
}

impl View {
    pub fn new(size: u16, z: u8, x: u32, y: u32) -> Self {
        let size = usize::from(size);
        Self {
            size,
            world: (size as f64) * f64::from(1u32 << z),
            left: f64::from(x) * size as f64,
            top: f64::from(y) * size as f64,
        }
    }

    /// Longitude at a distance from the left edge, in radians.
    fn lon(&self, x: f64) -> f64 {
        ((self.left + x) / self.world * 2.0 - 1.0) * std::f64::consts::PI
    }

    /// Latitude at a distance from the top edge, in radians.
    fn lat(&self, y: f64) -> f64 {
        ((1.0 - (self.top + y) / self.world * 2.0) * std::f64::consts::PI)
            .sinh()
            .atan()
    }
}

/// A radar as the center of its picture.
struct Center {
    sin: f64,
    cos: f64,
    lon: f64,
}

impl Center {
    fn of(radar: &Radar) -> Self {
        let (sin, cos) = radar.lat.to_radians().sin_cos();
        let lon = radar.lon.to_radians();
        Self { sin, cos, lon }
    }

    /// The cosine of the distance to a place, as an angle at the center of
    /// the earth, and the place in kilometers east and north of the radar on
    /// its picture. `lat` and `turn`, the longitude from the radar's, come
    /// as sine and cosine.
    fn project(&self, lat: (f64, f64), turn: (f64, f64)) -> (f64, f64, f64) {
        let near = self.sin * lat.0 + self.cos * lat.1 * turn.1;
        let east = EARTH_KM * lat.1 * turn.0 / near;
        let north = EARTH_KM * (self.cos * lat.0 - self.sin * lat.1 * turn.1) / near;
        (near, east, north)
    }
}

impl Part {
    /// Whether the picture reaches into a tile. Generous by a few
    /// kilometers: a picture too many costs one look, one too few a hole.
    pub fn touches(&self, view: &View) -> bool {
        let edge = view.size as f64;
        let lat = self.radar.lat.to_radians();
        let lon = self.radar.lon.to_radians();
        let lat = lat.clamp(view.lat(edge), view.lat(0.0)).to_degrees();
        let lon = lon.clamp(view.lon(0.0), view.lon(edge)).to_degrees();
        distance_km(lat, lon, self.radar) <= self.reach_km() + 10.0
    }
}

/// Draw a tile. Every pixel belongs to the nearest radar whose 256 km
/// picture has it, else to the nearest 512 km one, so the seams stand still
/// from frame to frame.
pub fn draw(view: &View, sweeps: &[(Part, Arc<Sweep>)]) -> Option<Vec<u8>> {
    struct Layer<'a> {
        part: Part,
        sweep: &'a Sweep,
        center: Center,
        /// The cosine at the edge of its circle.
        edge: f64,
        /// Per column, the longitude from the radar's as sine and cosine.
        turns: Vec<(f64, f64)>,
    }
    let layers: Vec<Layer> = sweeps
        .iter()
        .map(|(part, sweep)| {
            let center = Center::of(part.radar);
            let turns = (0..view.size)
                .map(|x| (view.lon(x as f64 + 0.5) - center.lon).sin_cos())
                .collect();
            Layer {
                part: *part,
                sweep,
                center,
                edge: (part.reach_km() / EARTH_KM).cos(),
                turns,
            }
        })
        .collect();

    // Two pixels in a byte: sixteen colors need no more.
    let mut packed = vec![0u8; view.size * view.size / 2];
    if !layers.is_empty() {
        for y in 0..view.size {
            let lat = view.lat(y as f64 + 0.5).sin_cos();
            let km = std::f64::consts::TAU * EARTH_KM * lat.1 / view.world;
            for x in 0..view.size {
                let mut best: Option<(bool, f64, u8)> = None;
                for layer in &layers {
                    let (near, east, north) = layer.center.project(lat, layer.turns[x]);
                    let fine = !layer.part.wide;
                    if near < layer.edge || best.is_some_and(|b| (b.0, b.1) >= (fine, near)) {
                        continue;
                    }
                    let scale = layer.part.km_per_pixel();
                    let (column, row) = (MIDDLE + east / scale, MIDDLE - north / scale);
                    let inside = (0.0..SIDE as f64).contains(&column)
                        && (RAIN_ROWS.start as f64..RAIN_ROWS.end as f64).contains(&row);
                    if inside {
                        let rain = layer.sweep.read(column, row, km / scale);
                        best = Some((fine, near, rain));
                    }
                }
                let rain = best.map_or(0, |b| b.2);
                packed[(y * view.size + x) / 2] |= if x % 2 == 0 { rain << 4 } else { rain };
            }
        }
    }
    encode(view.size as u32, &packed).ok()
}

fn encode(size: u32, packed: &[u8]) -> Result<Vec<u8>, png::EncodingError> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, size, size);
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_depth(png::BitDepth::Four);
    let colors = || std::iter::once([0; 4]).chain(RAIN.iter().map(|(_, ours)| *ours));
    encoder.set_palette(
        colors()
            .flat_map(|c| [c[0], c[1], c[2]])
            .collect::<Vec<_>>(),
    );
    encoder.set_trns(colors().map(|c| c[3]).collect::<Vec<_>>());
    encoder.set_compression(png::Compression::Fast);
    encoder.set_filter(png::Filter::NoFilter);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(packed)?;
    writer.finish()?;
    Ok(out)
}

/// Pictures for the tests, drawn here. The Bureau's own are not ours to
/// keep.
#[cfg(test)]
pub mod samples {
    use super::*;

    /// A picture like the Bureau's: `rain(column, row)` gives the step, 0 for
    /// dry, below the gray strip and above the black line of text.
    pub fn picture(rain: impl Fn(usize, usize) -> u8) -> Vec<u8> {
        const GRAY: u8 = 16;
        const BLACK: u8 = 17;
        let mut pixels = Vec::with_capacity(SIDE * SIDE);
        for row in 0..SIDE {
            for column in 0..SIDE {
                pixels.push(match row {
                    4..=13 if column % 3 == 0 => BLACK,
                    0..=15 => GRAY,
                    496.. if column % 2 == 0 => BLACK,
                    _ => rain(column, row),
                });
            }
        }
        let mut colors = vec![[0, 0, 0]];
        colors.extend(RAIN.iter().map(|(bureau, _)| *bureau));
        colors.extend([[192, 192, 192], [0, 0, 0]]);
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, SIDE as u32, SIDE as u32);
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_palette(colors.concat());
        encoder.set_trns(vec![0]);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&pixels).unwrap();
        writer.finish().unwrap();
        out
    }

    /// The tile over a place, and the pixel of the place in it.
    pub fn tile_over(lat: f64, lon: f64, size: u16, z: u8) -> ((u32, u32), (usize, usize)) {
        let turns = lat.to_radians().tan().asinh() / std::f64::consts::PI;
        let tiles = f64::from(1u32 << z);
        let x = (lon + 180.0) / 360.0 * tiles;
        let y = (1.0 - turns) / 2.0 * tiles;
        let pixel = |v: f64| (v.fract() * f64::from(size)) as usize;
        ((x as u32, y as u32), (pixel(x), pixel(y)))
    }

    /// A drawn tile's pixels as red, green, blue and alpha.
    pub fn pixels(tile: &[u8]) -> (usize, Vec<[u8; 4]>) {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(tile));
        decoder.set_transformations(png::Transformations::EXPAND);
        let mut reader = decoder.read_info().unwrap();
        let mut out = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut out).unwrap();
        assert_eq!(frame.color_type, png::ColorType::Rgba);
        let pixels = out.as_chunks::<4>().0.to_vec();
        (frame.width as usize, pixels)
    }

    /// Our color for a step of rain.
    pub fn ours(step: u8) -> [u8; 4] {
        match step {
            0 => [0; 4],
            n => RAIN[usize::from(n) - 1].1,
        }
    }

    /// The names under which a product's last two hours stand on the server.
    pub fn names(product: u32, now: i64) -> Vec<String> {
        let minute = if product % 10 == 1 { 60 } else { 240 };
        let newest = (now - 60 - minute).div_euclid(300) * 300 + minute;
        (0..24)
            .map(|n| newest - n * 300)
            .map(|named| {
                let time = chrono::DateTime::from_timestamp(named, 0).unwrap();
                format!("IDR{product:03}.T.{}.png", time.format("%Y%m%d%H%M"))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::samples::*;
    use super::*;

    const SYDNEY: (f64, f64) = (-33.87, 151.21);

    fn part(product: u32) -> Part {
        let (radar, wide) = by_product(product).unwrap();
        Part {
            radar,
            wide,
            age: 0,
        }
    }

    /// Where a place is in a radar's picture.
    fn place(product: u32, lat: f64, lon: f64) -> (f64, f64) {
        let part = part(product);
        let center = Center::of(part.radar);
        let turn = lon.to_radians() - center.lon;
        let (_, east, north) = center.project(lat.to_radians().sin_cos(), turn.sin_cos());
        let scale = part.km_per_pixel();
        (MIDDLE + east / scale, MIDDLE - north / scale)
    }

    #[test]
    fn a_radar_is_the_middle_of_its_picture_and_the_corners_are_where_the_bureau_says() {
        for radar in RADARS {
            let (column, row) = place(u32::from(radar.number) * 10 + 2, radar.lat, radar.lon);
            assert!((column - 255.5).abs() < 1e-6 && (row - 255.5).abs() < 1e-6);
        }
        // From IDR712.map and IDR711.map.
        for (product, corners) in [
            (
                712,
                [
                    (-35.96308, 148.37692, 0.0, 512.0),
                    (-31.36029, 148.52473, 0.0, 0.0),
                    (-31.35981, 153.91734, 512.0, 0.0),
                    (-35.96250, 154.06642, 512.0, 512.0),
                ],
            ),
            (
                711,
                [
                    (-38.13865, 145.39737, 0.0, 512.0),
                    (-28.97815, 145.98595, 0.0, 0.0),
                    (-28.97651, 156.47516, 512.0, 0.0),
                    (-38.13633, 157.06842, 512.0, 512.0),
                ],
            ),
        ] {
            for (lat, lon, column, row) in corners {
                let at = place(product, lat, lon);
                assert!(
                    (at.0 - column).abs() < 2.5 && (at.1 - row).abs() < 2.5,
                    "{product} {lat} {lon}: {at:?}"
                );
            }
        }
    }

    #[test]
    fn every_step_has_its_color_and_the_strip_and_the_text_are_no_rain() {
        // A column of the picture per step, over the strip and the text too.
        let sweep = decode(&picture(|column, _| (column / 32) as u8)).unwrap();
        for step in 0..16u8 {
            let column = i64::from(step) * 32 + 16;
            assert_eq!(sweep.at(column, 200), f64::from(step));
        }
        let hidden = (0..16).chain(496..512).flat_map(|row| {
            let row = row * SIDE;
            sweep.0[row..row + SIDE].iter()
        });
        // Between the letters of the text line lies the picture's own rain.
        assert!(hidden.clone().take(16 * SIDE).all(|step| *step == 0));
        assert!(hidden.clone().skip(16 * SIDE).step_by(2).all(|s| *s == 0));
        // None of it is read, whatever it shows.
        assert_eq!(sweep.at(500, 3), sweep.at(500, 16));

        for bad in [&b"no picture"[..], &picture(|_, _| 1)[..400]] {
            assert!(decode(bad).is_none());
        }
        let small = encode(256, &[0x11; 256 * 128]).unwrap();
        assert!(decode(&small).is_none(), "another size");
    }

    fn color_at(sweeps: &[(Part, Arc<Sweep>)], lat: f64, lon: f64, z: u8) -> [u8; 4] {
        let ((x, y), (column, row)) = tile_over(lat, lon, 512, z);
        let tile = draw(&View::new(512, z, x, y), sweeps).unwrap();
        let (width, pixels) = pixels(&tile);
        assert_eq!((width, pixels.len()), (512, 512 * 512));
        pixels[row * width + column]
    }

    fn sweep(product: u32, rain: impl Fn(usize, usize) -> u8) -> (Part, Arc<Sweep>) {
        (part(product), Arc::new(decode(&picture(rain)).unwrap()))
    }

    #[test]
    fn rain_lands_where_the_radar_saw_it() {
        // Heavy rain in the picture's pixels around Newcastle, 130 km from
        // Sydney's radar; dry elsewhere.
        let (lat, lon) = (-32.93, 151.78);
        let (column, row) = place(712, lat, lon);
        let near = |a: usize, b: f64| (a as f64 + 0.5 - b).abs() < 6.0;
        let sweeps = [sweep(712, |c, r| {
            if near(c, column) && near(r, row) {
                10
            } else {
                0
            }
        })];
        for z in [5, 6, 7] {
            assert_eq!(color_at(&sweeps, lat, lon, z), ours(10), "zoom {z}");
            assert_eq!(color_at(&sweeps, lat - 0.2, lon, z), ours(0), "zoom {z}");
            assert_eq!(color_at(&sweeps, lat, lon - 0.2, z), ours(0), "zoom {z}");
        }
    }

    #[test]
    fn the_nearest_radar_draws_and_the_wide_picture_fills_the_rest() {
        let sweeps = [
            sweep(712, |_, _| 8),
            sweep(32, |_, _| 12),
            sweep(711, |_, _| 3),
        ];
        // Over each radar its own picture, in either order.
        let turned = [sweeps[1].clone(), sweeps[2].clone(), sweeps[0].clone()];
        for sweeps in [&sweeps, &turned] {
            assert_eq!(color_at(sweeps, -33.70, 151.20, 7), ours(8));
            assert_eq!(color_at(sweeps, -34.26, 150.87, 7), ours(12));
            // 230 km north, under the strip of Sydney's 256 km picture.
            assert_eq!(color_at(sweeps, -31.45, 151.21, 7), ours(3));
            // 400 km out, where only the wide picture reaches.
            assert_eq!(color_at(sweeps, -33.70, 155.50, 7), ours(3));
            // Past every circle.
            assert_eq!(color_at(sweeps, -33.70, 158.00, 7), ours(0));
        }
        // Without the wide one, the strip hides what no one else sees.
        assert_eq!(color_at(&sweeps[..1], -31.45, 151.21, 7), ours(0));
    }

    #[test]
    fn a_picture_is_fetched_only_for_the_tiles_it_reaches() {
        let touches = |lat, lon, z| {
            let ((x, y), _) = tile_over(lat, lon, 512, z);
            part(712).touches(&View::new(512, z, x, y))
        };
        assert!(touches(-33.70, 151.21, 7));
        assert!(touches(-31.60, 151.21, 7));
        assert!(touches(-33.70, 151.21, 0));
        assert!(!touches(-33.70, 158.00, 7));
        assert!(!touches(28.50, -81.40, 3));
    }

    fn listing(products: &[u32], now: i64) -> Vec<String> {
        products.iter().flat_map(|p| names(*p, now)).collect()
    }

    /// Both pictures of each radar.
    fn both(radars: &[&'static Radar]) -> Vec<u32> {
        let numbers = radars.iter().map(|r| u32::from(r.number) * 10);
        numbers.flat_map(|n| [n + 1, n + 2]).collect()
    }

    fn at(text: &str) -> i64 {
        let time = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S");
        time.unwrap().and_utc().timestamp()
    }

    fn products(step: &Step) -> Vec<u32> {
        step.parts.iter().map(Part::product).collect()
    }

    #[test]
    fn a_home_gets_the_few_radars_around_it() {
        let now = at("2026-12-25 09:12:30");
        let chosen = |lat, lon| {
            let near = near(lat, lon);
            let steps = steps(&listing(&both(&near), now), &near, now);
            steps.last().map(products).unwrap_or_default()
        };
        // Sydney, Wollongong, Newcastle, Canberra, and Sydney's wide one.
        assert_eq!(chosen(SYDNEY.0, SYDNEY.1), [712, 32, 42, 402, 711]);
        // Goulburn, between Canberra and Wollongong.
        assert_eq!(chosen(-34.75, 149.72), [402, 32, 712, 552, 401]);
        // Melbourne has two radars 20 km apart: one of them is enough.
        assert_eq!(chosen(-37.81, 144.96), [12, 492, 682, 952, 11]);
        assert_eq!(chosen(-23.70, 133.88), [252, 251]);
        assert!(chosen(28.5, -81.4).is_empty());
        assert_eq!(pattern(&near(-23.70, 133.88)), "IDR{252,251}.T.*");
        assert_eq!(pattern(&near(-37.81, 144.96)[..1]), "IDR{012,011}.T.*");
    }

    #[test]
    fn the_loop_has_even_steps_and_each_names_its_pictures() {
        let now = at("2026-12-25 09:12:30");
        let near = near(SYDNEY.0, SYDNEY.1);
        let names = listing(&both(&near), now);
        let steps = steps(&names, &near, now);
        assert_eq!(steps.len(), STEPS);
        assert_eq!(steps[STEPS - 1].time, at("2026-12-25 09:10:00"));
        assert!(steps.windows(2).all(|s| s[1].time - s[0].time == 600));
        for step in &steps {
            // The scan of a minute ago, from every radar.
            assert!(step.parts.iter().all(|p| p.age == 1), "{step:?}");
            for product in products(step) {
                assert!(names.contains(&step.file(product).unwrap()));
            }
            assert_eq!(step.file(1142), None);
            let id = step.id();
            assert!(super::super::is_frame_id(&id), "{id}");
            assert_eq!(Step::parse(&id).as_ref(), Some(step));
        }
        let newest = &steps[STEPS - 1];
        assert_eq!(
            newest.id(),
            format!("{}-712x1-32x1-42x1-402x1-711x1", newest.time)
        );
        assert_eq!(newest.file(712).unwrap(), "IDR712.T.202612250909.png");
        assert_eq!(newest.file(32).unwrap(), "IDR032.T.202612250909.png");
        assert_eq!(newest.file(711).unwrap(), "IDR711.T.202612250911.png");
        for bad in [
            "",
            "older",
            "1766653800-713x1",
            "1766653800-712x10",
            "1-712",
        ] {
            assert_eq!(Step::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_late_radar_holds_the_newest_step_for_five_minutes_and_a_silent_one_never() {
        let near = near(SYDNEY.0, SYDNEY.1);
        let loop_at = |now: i64, late: &dyn Fn(&str) -> bool| {
            let mut names = listing(&both(&near), now);
            names.retain(|name| !late(name));
            steps(&names, &near, now)
        };
        let late = |name: &str| name == "IDR032.T.202612250909.png";
        let newest = |now: i64, late: &dyn Fn(&str) -> bool| loop_at(now, late).pop().unwrap();
        assert_eq!(
            newest(at("2026-12-25 09:13:00"), &late).time,
            at("2026-12-25 09:00:00")
        );
        let step = newest(at("2026-12-25 09:15:00"), &late);
        assert_eq!(step.time, at("2026-12-25 09:10:00"));
        // It gives its scan before that one.
        assert_eq!(step.file(32).unwrap(), "IDR032.T.202612250904.png");
        // Wollongong has sent nothing at all: the next radars stand in.
        let silent = |name: &str| name.starts_with("IDR03");
        let step = newest(at("2026-12-25 09:13:00"), &silent);
        assert_eq!(step.time, at("2026-12-25 09:10:00"));
        assert_eq!(products(&step), [712, 42, 402, 962, 711]);
        // All of them silent: no loop, not an empty one.
        assert!(loop_at(at("2026-12-25 09:13:00"), &|_| true).is_empty());
    }
}
