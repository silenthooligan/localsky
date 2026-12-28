// The Bureau of Meteorology's weather radars. Generated, not typed: number,
// name and position from the `IDR<number>2.map` files in
// ftp://ftp.bom.gov.au/anon/gen/radar_transparencies/map/ (read
// 2026-12-25), one line per radar that publishes both a 256 km and a 512 km
// picture. A file states the projection too: gnomonic, for all of them.
//
// Everything a picture needs beyond that is the same for every radar and
// stands with the code that draws it (src/api/radar_tiles/bom.rs).

/// One radar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Radar {
    /// The Bureau's number, the middle of its file names (`IDR712`).
    pub number: u16,
    pub name: &'static str,
    pub lat: f64,
    pub lon: f64,
}

const fn radar(number: u16, name: &'static str, lat: f64, lon: f64) -> Radar {
    Radar {
        number,
        name,
        lat,
        lon,
    }
}

/// How far a radar still sees rain. At this distance its beam is some eight
/// kilometers up; past it a home has pictures, but not of its own sky.
pub const REACH_KM: f64 = 300.0;

const EARTH_KM: f64 = 6371.0;

/// Kilometers along the ground.
pub fn distance_km(lat: f64, lon: f64, radar: &Radar) -> f64 {
    let (a, b) = (lat.to_radians(), radar.lat.to_radians());
    let cos = a.sin() * b.sin() + a.cos() * b.cos() * (lon - radar.lon).to_radians().cos();
    EARTH_KM * cos.clamp(-1.0, 1.0).acos()
}

/// Whether a radar sees the sky over this place.
pub fn reaches(lat: f64, lon: f64) -> bool {
    RADARS
        .iter()
        .any(|radar| distance_km(lat, lon, radar) <= REACH_KM)
}

#[rustfmt::skip]
pub const RADARS: &[Radar] = &[
    radar(1, "Broadmeadows", -37.691, 144.946),
    radar(2, "Melbourne", -37.852, 144.752),
    radar(3, "Wollongong", -34.2639, 150.8739),
    radar(4, "Newcastle", -32.7317, 152.02499),
    radar(6, "Geraldton", -28.8, 114.7),
    radar(7, "Wyndham", -15.453, 128.119),
    radar(8, "Gympie", -25.967, 152.58299),
    radar(10, "Darwin Ap", -12.425, 130.89101),
    radar(14, "Mt Gambier", -37.75, 140.78),
    radar(16, "Port Hedland", -20.3719, 118.6317),
    radar(17, "Broome", -17.945, 122.225),
    radar(19, "Cairns", -16.817, 145.683),
    radar(22, "Mackay", -21.117, 149.217),
    radar(23, "Gladstone", -23.85, 151.267),
    radar(24, "Bowen", -19.886, 148.075),
    radar(25, "Alice Springs", -23.817, 133.89999),
    radar(26, "Perth Ap", -31.933, 115.967),
    radar(27, "Woomera", -31.157, 136.80299),
    radar(28, "Grafton", -29.622, 152.951),
    radar(29, "Learmonth", -22.104, 113.998),
    radar(31, "Albany", -34.95, 117.8),
    radar(32, "Esperance", -33.83, 121.892),
    radar(33, "Ceduna", -32.131, 133.69501),
    radar(36, "Mornington Is", -16.666, 139.16701),
    radar(37, "Hobart", -42.833, 147.50999),
    radar(38, "Newdegate", -33.097, 119.0087),
    radar(39, "Halls Creek", -18.231, 127.663),
    radar(40, "Canberra", -35.6628, 149.5108),
    radar(41, "Willis Is", -16.3, 149.983),
    radar(42, "Katherine", -14.513, 132.446),
    radar(44, "Giles", -25.03, 128.3),
    radar(46, "Sellicks Hill", -35.33, 138.5),
    radar(48, "Kalgoorlie", -30.785, 121.452),
    radar(49, "Yarrawonga", -36.03, 146.02299),
    radar(50, "Marburg", -27.608, 152.539),
    radar(52, "NW Tasmania", -41.181, 145.57899),
    radar(53, "Moree", -29.5, 149.85001),
    radar(55, "Wagga Wagga", -35.167, 147.467),
    radar(56, "Longreach", -23.43, 144.28999),
    radar(58, "South Doodlakine", -31.777, 117.9529),
    radar(62, "Norfolk Is", -29.04, 167.94),
    radar(63, "Darwin", -12.457, 130.925),
    radar(64, "Adelaide", -34.617, 138.46899),
    radar(66, "Brisbane", -27.7181, 153.24001),
    radar(67, "Warrego", -26.44, 147.3492),
    radar(68, "Bairnsdale", -37.8876, 147.5755),
    radar(69, "Namoi", -31.024, 150.1915),
    radar(70, "Perth", -32.3917, 115.8669),
    radar(71, "Sydney", -33.7008, 151.2095),
    radar(72, "Emerald", -23.5498, 148.239),
    radar(74, "Greenvale", -18.997, 144.995),
    radar(75, "Mt Isa", -20.7112, 139.55499),
    radar(76, "Hobart Mt Koonya", -43.112, 147.806),
    radar(77, "Arafura", -11.649, 133.38),
    radar(78, "Weipa", -12.671, 141.922),
    radar(79, "Watheroo", -30.36, 116.2922),
    radar(93, "Brewarrina", -29.9696, 146.8129),
    radar(94, "Hillston", -33.5519, 145.52859),
    radar(95, "Rainbow", -35.9975, 142.01331),
    radar(96, "Yeoval", -32.74442, 148.7081),
    radar(97, "Mildura", -34.2871, 141.59821),
    radar(98, "Taroom", -25.696, 149.89799),
    radar(106, "Townsville", -19.4196, 146.55099),
    radar(107, "Richmond", -20.75178, 143.14145),
    radar(108, "Toowoomba", -27.2743, 151.9924),
    radar(111, "Karratha", -20.9924, 116.8758),
    radar(112, "Gove Ap", -12.26898, 136.82043),
    radar(114, "Carnarvon", -24.883, 113.667),
];
