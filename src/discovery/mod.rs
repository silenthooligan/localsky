// Native LAN device discovery (Phase E2 of the device-parity effort).
//
// Finds hardware on the local network without going through Home Assistant,
// so a gateway can be onboarded in LocalSky's own UI (the Music-Assistant
// "it just appears" experience): Ecowitt gateways via their UDP broadcast
// protocol, OpenSprinkler by address, ESPHome devices over mDNS. The host may be multi-homed (the host may have a NIC
// on both the app subnet and the sensor subnet); discovery broadcasts on
// every interface so a gateway on any attached subnet is found.

pub mod ecowitt;
pub mod esphome;
pub mod opensprinkler;
pub mod reach;
pub mod sweep;

pub use ecowitt::DiscoveredGateway;
pub use reach::Reach;

/// Every Ecowitt gateway a scan can find: the ones that answer a broadcast,
/// and the ones the sweep reached one address at a time. A gateway found both
/// ways counts once, by its address.
pub fn all_gateways(
    heard: Vec<DiscoveredGateway>,
    reached: Vec<DiscoveredGateway>,
) -> Vec<DiscoveredGateway> {
    let mut all = heard;
    for gw in reached {
        if !all.iter().any(|g| g.ip == gw.ip) {
            all.push(gw);
        }
    }
    all
}
