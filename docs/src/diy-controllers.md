# DIY controllers

Connect a relay controller through ESPHome, HTTP or MQTT. The board must implement reliable valve control and its own maximum-runtime shutoff. LocalSky supplies planning and commands; firmware remains responsible for responding safely when the network or server disappears.

| Path | Controller kind | Board needs | You get back |
|---|---|---|---|
| **ESPHome** | `esphome_native` | ESPHome with `api:` | the state of every zone, zone discovery |
| **HTTP / REST** | `http_generic` | a tiny HTTP server | full status, zone discovery, wizard "test connection" |
| **MQTT** | `mqtt_command` | an MQTT client | optional state, availability, and flow readback |

All run entirely on your LAN, no cloud, no account. LocalSky always owns the
watering decision and the run duration; the board just opens and closes valves.

## An ESPHome device

LocalSky speaks ESPHome's own protocol, so a board that runs ESPHome needs no
MQTT broker and no Home Assistant.

### 1. Prepare the board

The board's ESPHome configuration needs an API with an encryption key, and a
switch or a valve for each zone:

```yaml
api:
  encryption:
    key: "PUT-YOUR-OWN-KEY-HERE"

switch:
  - platform: gpio
    id: front_lawn
    name: "Front Lawn"
    pin: GPIO16
    restore_mode: ALWAYS_OFF
    on_turn_on:
      - script.execute: front_lawn_limit
    on_turn_off:
      - script.stop: front_lawn_limit

script:
  - id: front_lawn_limit
    then:
      - delay: 125min
      - switch.turn_off: front_lawn
```

ESPHome's documentation has a button that makes a key. Install the configuration
on the board as you always do.

- `restore_mode: ALWAYS_OFF` keeps the valve shut after a power cut.
- The script is the board's own limit. LocalSky ends every run itself, and the
  script closes the valve when LocalSky or the network is gone. The longest run
  LocalSky starts is two hours.
- The switch has to report its state. A `gpio` switch does. A `template` switch
  needs `optimistic: true` or a `lambda`, otherwise LocalSky cannot tell that a
  zone has closed and says so at every run.
- A `template` valve says that it is open after every restart of the board, until
  it is told otherwise, and LocalSky then shows water where there is none. Give
  the valve a `lambda` that reads the relay, such as
  `return id(front_relay).state ? VALVE_OPEN : VALVE_CLOSED;`. Without a relay to
  read, use `restore_mode: RESTORE`. Do not use `RESTORE_AND_CALL`: it opens a
  valve again that was open when the power went out.
- A motor valve may take up to 15 seconds to report that it is open, and again to
  report that it is closed. If it takes longer, LocalSky says that the command is
  not confirmed.

### 2. Add it to LocalSky

1. Open <kbd>Settings</kbd>, **Devices**, and press <kbd>Add a device</kbd>, **Controller**, **ESPHome device**.
2. Enter the board's IP address and the key. Give the board a fixed address in your router. A name that ends in `.local` works only where the server running LocalSky can look it up; a container often cannot.
3. Press <kbd>Scan zones</kbd>. LocalSky connects and lists the board's switches and valves.
4. Save. LocalSky connects to the board at once.

In the setup wizard, <kbd>Scan my network</kbd> finds ESPHome boards that
announce themselves. It cannot find them when LocalSky runs on Docker's own
network. Add the board with its address there.

### 3. Water the first zone

1. Open <kbd>Settings</kbd>, **Zones**, open a zone, and choose the switch or valve under **Controller station**. It is stored as `switch.front_lawn` or `valve.front_lawn`.
2. Press <kbd>Test run</kbd> while you can see the sprinklers.

The zone shows as running when the board reports that the switch is on, and as
stopped when the board reports that it is off. If the board does not answer,
LocalSky says whether the command was not sent, or was sent and not confirmed. A
zone that may be open is closed again when its run would have ended. If the board
is away at that moment, LocalSky closes the zone as soon as the board is back. It
never repeats a command that went out just to find out what it did.

### A board with ESPHome's sprinkler component

Choose the `valve_switch` of each valve, which opens that one valve.

**Do not choose the `main_switch`.** It waters the whole yard, one valve after the
other. It is in the list all the same, because ESPHome does not mark it. The
component's other switches, such as auto-advance and the valve enable switches,
are marked as configuration and are not listed.

- The component opens one valve at a time. LocalSky's schedules and Quick Run do
  the same. When you start a second zone by hand, the component closes the first.
- Switching off any of its valves ends all watering of the component, even when
  that valve was closed already. So LocalSky first asks the board, and switches a
  zone off only when the board does not say that it is closed. When you stop
  everything, LocalSky switches off every zone.
- Connect such a board as an ESPHome device, not over MQTT or HTTP. There LocalSky
  switches a zone off a second time about half a minute after its run, and that
  ends the watering of the next zone.
- LocalSky waits 15 seconds for a valve to open. The component adds up its delays
  before that: the pause between two valves (`valve_open_delay` or
  `valve_overlap`) and the pump's delays. Keep each of them to a few seconds. If a
  valve opens later, LocalSky says that the start is not confirmed, and still
  closes the valve when its run would have ended.
- The component closes a valve after its own `run_duration`. Set it longer than
  the longest run you give the zone in LocalSky, or the board ends the run early.
- Leave auto-advance off, or the board opens the next valve by itself.

### When it does not connect

| LocalSky says | What to do |
|---|---|
| the device does not accept the encryption key | copy the key again from the board's configuration |
| the device asks for an encryption key | enter the key |
| the device does not use encryption | add a key under `api:` in the board's configuration, or leave the field empty |
| the device still asks for the old API password | ESPHome removed that password in 2026.1.0. Replace it with an encryption key, install, and enter the key |
| the device lists more switches and valves than LocalSky takes | LocalSky takes up to 512 from one board. Mark what is not a zone with `internal: true` in the board's configuration |

LocalSky connects again by itself after the board or the network was away.
ESPHome allows a limited number of connections at a time; Home Assistant and
ESPHome's log window each use one.

The entry in the configuration file:

```toml
[[controllers]]
id = "garden_board"
default = true
kind = "esphome_native"

[controllers.config]
host = "192.0.2.60"
port = 6053
encryption_key = "the key from the board's configuration"
```

MQTT and HTTP, below, stay as they are. MQTT is the better choice for a board
that also reports a flow meter.

## Path 1: the HTTP contract (`http_generic`)

Implement these five endpoints on your board and LocalSky polls + commands it
exactly like a boxed controller. An optional bearer token is sent as
`Authorization: Bearer <token>` on every request when you set `bearer_token`.

| Method & path | Body | Purpose |
|---|---|---|
| `GET /status` | (none) | current state (see shape below) |
| `GET /zones` | (none) | zone list for the wizard's "scan zones" |
| `POST /zone/{id}/run` | `{"seconds": 600}` | start zone `{id}` for N seconds |
| `POST /zone/{id}/stop` | (none) | stop zone `{id}` |
| `POST /stop_all` | (none) | stop every zone |

Success is any HTTP `2xx`. Return `401` for a bad token. `{id}` is whatever
string your board uses (`"1"`, `"back_yard"`, ...); it's what you put in each
zone's **controller station** field.

`GET /status` response (only `zones` is required; everything else is optional):

```json
{
  "firmware": "1.0.0",
  "zones": [
    { "id": "1", "running": true, "remaining_s": 120 },
    { "id": "2", "running": false }
  ],
  "flow_gpm": 3.5,
  "rain": false
}
```

Send `running` in every answer and for every zone, also when it is `false`. A
zone without it counts as unknown, never as closed. A board that sends it only
while a zone runs waters as planned, but LocalSky cannot tell you that the valve
closed.

A board that includes `flow_gpm` is telling LocalSky a flow meter is wired in;
omit it if you have none. `GET /zones` returns `{"zones":[{"id":"1","name":"Back Yard"}]}`.

LocalSky config:

```toml
[[controllers]]
id = "diy"
default = true
kind = "http_generic"

[controllers.config]
base_url = "http://192.0.2.50"
# bearer_token = "optional-shared-secret"
poll_interval_s = 10
```

Set each zone's `controller_id = "diy"` and its `controller_station` to the
board's zone id. You do not have to look one up: the zone editor's
**Controller station** field lists what `GET /zones` reports, by name, and
stores its id. In the setup wizard, **Test connection** hits `GET /status`
and **Scan zones** imports `GET /zones`, just like OpenSprinkler.

**Contract notes for firmware authors:**

- `seconds` is a positive integer. LocalSky caps a single run at 7200s (2h)
  before sending, but your board should enforce its own max-runtime watchdog
  too, to stop a timed run even if the network or server is lost. The reference
  sketch in `examples/http/` does this.
- `run`, `stop`, and `stop_all` are `POST`s. LocalSky sends a JSON body
  (`{"seconds":N}` for run, `{}` for stop / stop_all); accept and ignore an
  empty or `{}` body on stop.
- Security: set `bearer_token` and check it on the board (constant-time compare
  if you can). On an untrusted segment, terminate TLS in front of the board;
  LocalSky pins the resolved IP and follows no redirects.
- Forward-compatible: your board may include extra fields in `/status` (for
  example a `contract_version`); LocalSky ignores fields it doesn't recognize.

## Path 2: MQTT with state readback (`mqtt_command`)

If your board already speaks MQTT (ESPHome, Tasmota, Zigbee2MQTT, a bare
relay), use `mqtt_command`. LocalSky publishes an on/off payload per zone, and
LocalSky owns the shutoff timer. It waits until the broker has acknowledged each
command. A broker that stays silent for 5 seconds gives an error, and the stop is
tried again.

In **Settings, Devices**, add a controller, choose **DIY board (MQTT)** and enter
the broker. Under **Its zones**, add a row for each zone: the topic that starts
and stops it, the two messages, and the topic the board reports its state on.
The state topic is optional. With one, the dashboard shows what the board says.

The same in `localsky.toml`:

```toml
[[controllers]]
id = "diy"
default = true
kind = "mqtt_command"

[controllers.config]
broker_host = "192.0.2.10"
availability_topic = "localsky-irrig/status"     # "online" / "offline" (LWT)
flow_topic = "localsky-irrig/sensor/flow_gpm/state"

[controllers.config.zone_command_map.back_yard]
topic       = "localsky-irrig/switch/zone_1/command"   # LocalSky -> board
state_topic = "localsky-irrig/switch/zone_1/state"     # board -> LocalSky
# on_payload / off_payload default to "ON" / "OFF"
# state_on_payload defaults to on_payload; matching is case-insensitive
```

For a broker that accepts TLS, set `broker_port` (usually 8883) and `tls = true`.
A certificate from your own authority needs
[`LOCALSKY_EXTRA_CA_CERTS`](notifications.md#your-own-certificate-authority).

Without a `state_topic`, a stop counts as done once the broker has acknowledged
it, because nothing says what the valve did, and LocalSky reports running state
from its own run log. With it, the dashboard reflects what the board actually
says, and a stop counts as done only when the topic reads off. A valve that has
not read off after 8 seconds is asked again. If it still has not after about half
a minute, you get an alert and LocalSky keeps trying. So the board must publish
its state right after every command, or keep it on the broker as a retained
message.

This starts with the first state LocalSky can read. Until then the zone works as
if it had no `state_topic`. If the zone has watered and still nothing readable
came in, **Irrigation** names the zone and says that LocalSky cannot tell whether
its valve closed. Name the field that holds the state, as described below, or
remove the `state_topic` if the board does not report.

### State payloads: plain or JSON

State readback compares the **whole** `state_topic` payload against
`state_on_payload` and `off_payload`, and parses the **whole** `flow_topic`
payload as a number. Capital letters do not matter. `ON`, `1`, `true` and `open`
count as the same word, and so do `OFF`, `0`, `false` and `closed`: a board that
is told `ON` may report `true`. The zone's own words come first, so a relay that
opens on `0` and closes on `1` is read the right way round.

When the state is a field of a JSON message, name that field in
`state_json_path`. A message without that field says nothing about the valve:

- **ESPHome** publishes plain `ON` / `OFF` on its state topic, this works out of the box (it's what the reference firmware in `examples/esphome/` uses). A board with ESPHome's `sprinkler` component is the exception: connect it [as an ESPHome device](#a-board-with-esphomes-sprinkler-component).
- **Tasmota** publishes plain `ON` / `OFF` on `stat/<device>/POWER`, point `state_topic` there (not the JSON `tele/<device>/STATE`):
  ```toml
  [controllers.config.zone_command_map.back_yard]
  topic            = "cmnd/garage/POWER1"
  on_payload       = "1"
  off_payload      = "0"
  state_topic      = "stat/garage/POWER1"
  state_on_payload = "ON"
  ```
- **Zigbee2MQTT** publishes JSON (`{"state":"ON"}` and more) on
  `zigbee2mqtt/<name>`. Set `state_json_path` to the field that says on or off:
  ```toml
  [controllers.config.zone_command_map.back_yard]
  topic           = "zigbee2mqtt/back_yard_valve/set"
  on_payload      = '{"state":"ON"}'
  off_payload     = '{"state":"OFF"}'
  state_topic     = "zigbee2mqtt/back_yard_valve"
  state_json_path = "state"
  ```
  LocalSky looks for the word that the command has in the same field, here `ON`
  and `OFF`. Plain `ON` and `OFF` work as commands too.
  A relay with several outputs has a field for each, such as `state_l1`. A dot
  goes one level down: `outputs.0.on` is the `on` of the first entry in `outputs`.

The same field is in the app: under **Settings**, then **Devices**, open the
controller. Each zone with a state topic has a **State field** there. Leave it
empty for a plain payload.

## Reference firmware

Two copy-and-flash starting points ship in the repo, one per path:

- **MQTT path:** [`examples/esphome/`](https://github.com/silenthooligan/localsky/tree/main/examples/esphome),
  an ESP32 relay board wired over MQTT with per-zone state, LWT availability, and
  an optional flow sensor. ESPHome speaks MQTT natively, so this is the smoothest
  beginner on-ramp. Edit the GPIO pins, drop in your Wi-Fi/MQTT secrets, and `esphome run`.
- **HTTP path:** [`examples/http/`](https://github.com/silenthooligan/localsky/tree/main/examples/http),
  a single ESP32 Arduino sketch implementing the five-endpoint contract above
  (plus optional bearer auth). Flash it, point the `http_generic` controller at
  the board's IP, and Test connection + Scan zones work end to end. The README
  there includes a `curl` script to exercise the contract from your laptop.

Pick ESPHome's own protocol for a board that runs ESPHome; pick MQTT if you
already run a broker or read a flow meter; pick HTTP if you want a
self-contained board with no broker and the richest wizard experience.
