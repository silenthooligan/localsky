# Devices and data ingest

Use these endpoints to inspect configured devices, discover channels, and receive supported sensor uploads. Paths use `/api/v1` unless stated otherwise. The parameters and fields of each route are under [Device routes](api-routes-devices.md) and [Weather routes](api-routes-weather.md).

## Devices

### `GET /api/v1/devices`

Every gateway, hub, controller, and cloud account LocalSky knows about, each with the sensors or zones it provides (the MA-style device view). Sorted by id.

A controller has `online`: `true` when it answers, `false` when it has not answered for a minute, and `null` while LocalSky does not know, for example right after a start. `last_seen_epoch` is when a controller that is online was last asked. Both are `null` for a source; [`GET /health`](api-errors.md) has the state of the sources.

### `GET /api/v1/devices/discover`

LAN discovery (Ecowitt gateways today). Broadcasts, and for a signed-in caller or a browser directly on the home network also asks address by address. Returns after 3 to 6 seconds with the gateways found, each with a suggested host the UI pre-fills into an `ecowitt_gw_poll` source.

## Sensors and weather history

These endpoints are mounted only when the history database is available (it is, in any normal Docker deployment with `/data` mounted).

| Endpoint | Method | Purpose |
|---|---|---|
| `/api/v1/sensors/soil` | GET | Soil-moisture channels for the zone picker |
| `/api/v1/sensors/discovered` | GET | Every relevant entity LocalSky can see, grouped by role (HA entities as `ha:<entity_id>`, local POST channels as `source:<src>:<key>`) |
| `/api/v1/sensors/manifest` | GET | Declarative entity inventory for the Home Assistant integration |
| `/api/v1/weather/history?hours=24` | GET | Recent observed-weather series (oldest to newest) for the headline fields; powers the dashboard sparklines |
| `/api/v1/weather/readings` | GET | Recent raw readings from the sensor-history table |

## Radar map data

Server-side data services for the radar map. Canonical prefix only (`/api/v1/radar/*`, no legacy `/api` alias). `windgrid`, `precip` and `tropical` are built from upstream feeds with server-side caching, so map panning does not hammer the upstreams, and the answers are kept in the database, so a restart does not fetch them again while they are good. On an upstream failure `windgrid` and `precip` return the kept answer while it is less than 2 hours old, and otherwise `502`, on which the frontend degrades the layer silently. Their `x-localsky-fetched-epoch` response header says when the answer was fetched, in Unix seconds. The frame and tile routes serve the animated radar: the server fetches each picture once and keeps it. They answer `404` on the public demo, without a data folder, and with `ui.radar.keep_tiles` off, and `502` when the source fails; the map then asks the sources itself. With authentication disabled they apply the same credential or network trust check as the configuration routes, and answer `401` to anyone else.

| Endpoint | Method | Purpose |
|---|---|---|
| `/api/v1/radar/windgrid?bbox=minLon,minLat,maxLon,maxLat` | GET | Wind field for the leaflet-velocity layer: a grib2json-style two-record array (U then V components in m/s) over an 8x8 grid clamped to the bbox. A point the model has no value for is `null` in both records. Always the forecast for the current hour, named in `refTime`. Fetched again after 30 minutes: the first request past that gets the kept answer at once and the next one the new answer |
| `/api/v1/radar/precip?bbox=minLon,minLat,maxLon,maxLat` | GET | Short-range precipitation nowcast grid: 8 future 15-minute frames (the next 2 hours) of mm-per-15-min values over the same 8x8 grid, plus a `max_mm` scale hint. A point the model has no value for is `null` in `values`, and `max_mm` leaves it out. Every frame lies ahead of the request. Fetched again after 15 minutes, the same way as `windgrid` |
| `/api/v1/radar/tropical` | GET | Basin-aware tropical cyclone GeoJSON, normalized from the NHC/CPHC, JMA, and JTWC feeds into one FeatureCollection (positions, tracks, forecast tracks, cones) plus a per-agency `sources` health array. Kept 10 minutes and never served older than that; when no agency answers, the collection is empty and every source says `ok: false` |
| `/api/v1/radar/frames/{provider}` | GET | The frame list of an animated source (`librewxr`, `rainviewer`, or `bom` where one of the Bureau of Meteorology's radars covers the home), in the shape RainViewer uses: `host`, `radar.past[]` and `radar.nowcast[]`, each `{time, path}`. `host` is this server's tile address. At most a minute old; while the source does not give a new list, the last good one, for up to 3 hours, with the header `x-localsky-source: silent` |
| `/api/v1/radar/tiles/{provider}{path}/{size}/{z}/{x}/{y}/2/1_1.png` | GET | One tile of a frame from that list, fetched from the source once and kept. A tile of the newest observed frame or of a forecast frame is kept for 15 minutes at most, because the source can still change it. For `bom` the server fetches and keeps the radars' own pictures and draws each tile from them. `size` is 256 or 512, `z` at most 7. `404` for anything else, with the header `x-localsky-tile: off` when this server keeps no tiles for now; `429` with `Retry-After` when the source's request budget is spent |
| `/api/v1/radar/tiles` | GET | `{keep, kept_bytes}`: whether tiles are kept, and how much; `kept_bytes` is `null` on a server without a folder for them |

### How the kept pictures behave

- Only pictures of areas someone looked at are fetched. Nothing is loaded ahead.
- A picture of a past frame is kept until an hour after the frame has left the loop. A forecast picture, and one of the newest frame, is fetched again after a few minutes.
- The pictures are in the folder `radar-tiles` in the data folder, which holds at most 200 MB.
- If the folder takes no more pictures, for example because the disk is full, the server stops handing them out and every map asks the sources itself. LocalSky tries the folder again every five minutes. The log has one line when it stops and one when it goes on.
- If the server cannot deliver, the map asks the source directly and tries the server again after about ten minutes.
- If one tile keeps failing while the rest loads, the loop plays with that gap, and the tile is tried again every few minutes.
- The regional layers and the base map always come straight from their sources.
- For the Bureau of Meteorology, a 256 km picture shows a pixel per kilometer; past it the nearest radar's 512 km picture fills in at half that detail.

## Data ingest

Push-style sensor receivers. Mounted at `/ingest/*` and `/api/v1/ingest/*`, and **unauthenticated by design** because the posting hardware cannot hold credentials; restrict receiver access to the network where the hardware posts. A source ID in a path is not authentication. Do not expose these to the internet: see [what to expose](reverse-proxy.md#what-to-expose).

| Endpoint | Method | Purpose |
|---|---|---|
| `/ingest/ecowitt` | POST | Ecowitt console "custom upload" receiver (form-encoded) |
| `/ingest/webhook/{id}` | POST | Generic HTTP webhook receiver for the configured webhook source `{id}` |

Both return `200` on successful parse so misconfigured downstreams do not trigger retry storms on the device.

[Device setup](devices.md) · [Sensor connections](sensors.md) · [API reference](api.md)
