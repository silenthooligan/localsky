# Weather routes

The weather now, the forecast, what was recorded, and the layers of the map.

Every address starts with `/api/v1`. [All routes](api-routes.md)

| Route | What it is for | Who may ask |
| --- | --- | --- |
| [`GET /forecast/archive`](#get-forecastarchive) | The forecasts as they were given | Signed in |
| [`GET /forecast/bias`](#get-forecastbias) | How right the forecast rain has been | Signed in |
| [`GET /forecast/snapshot`](#get-forecastsnapshot) | The forecast in use | Signed in |
| [`GET /forecast/stream`](#get-forecaststream) | The forecast in use, again with every change | Signed in |
| [`GET /forecast/tracks`](#get-forecasttracks) | The extra forecast models | Signed in |
| [`GET /forecast/window`](#get-forecastwindow) | Some hours of a forecast, with their sums | Signed in |
| [`GET /live/stream`](#get-livestream) | Weather, watering and forecast on one connection | Signed in |
| [`GET /radar/frames/{provider}`](#get-radarframesprovider) | The radar pictures of a source | Signed in or at home |
| [`GET /radar/precip`](#get-radarprecip) | The rain of the next two hours over a map | Signed in |
| [`GET /radar/tiles`](#get-radartiles) | Whether this server keeps radar pictures | Signed in or at home |
| [`GET /radar/tiles/{provider}/{tile}`](#get-radartilesprovidertile) | One tile of a radar picture | Signed in or at home |
| [`GET /radar/tropical`](#get-radartropical) | The tropical storms of the world | Signed in |
| [`GET /radar/windgrid`](#get-radarwindgrid) | The wind over a map | Signed in |
| [`GET /snapshot`](#get-snapshot) | The weather now | Signed in |
| [`GET /sources/openmeteo/models`](#get-sourcesopenmeteomodels) | The forecast models to choose from | Signed in |
| [`GET /stream`](#get-stream) | The weather now, again with every change | Signed in |
| [`GET /weather/history`](#get-weatherhistory) | The recorded weather of the last hours | Signed in |
| [`GET /weather/readings`](#get-weatherreadings) | What one source last sent | Signed in |

## `GET /forecast/archive`

The forecasts as they were given. Every forecast that was read, kept for 400 days: what was expected, never what fell. With `Accept: text/csv` the answer is a table and the header `X-Next-Cursor` has the cursor.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `cursor` | string | no | `next_cursor` of the page before. |
| `from` | integer | yes | The first hour, in Unix seconds. |
| `lead_h` | integer | no | Only forecasts made this many hours ahead. From 0 to 47. |
| `limit` | integer | no | How many rows one page has. From 1 to 5000. `1000` when left out. |
| `to` | integer | yes | The last hour, in Unix seconds; at most 400 days after `from`. |
| `track` | string | no | `merged` for the forecast the app uses, or the id of an extra model. `merged` when left out. |

| Status | What it says |
| --- | --- |
| `200` | One page. [`ArchivePage`](#archivepage) or `text/csv`. |
| `400` | A parameter is out of its range. |
| `503` | The server runs without a database. |

## `GET /forecast/bias`

How right the forecast rain has been.

| Status | What it says |
| --- | --- |
| `200` | A factor for each month. [`ForecastBias`](#forecastbias). |
| `503` | The server runs without a database. |

## `GET /forecast/snapshot`

The forecast in use. The first day is today in the configured time zone, also just after midnight.

| Status | What it says |
| --- | --- |
| `200` | The forecast. [`ForecastSnapshot`](#forecastsnapshot). |

## `GET /forecast/stream`

The forecast in use, again with every change. One event at once, then one with every change and at least every 30 seconds. A comment line keeps a quiet connection open.

| Status | What it says |
| --- | --- |
| `200` | Forecast events. A stream of events. |

| Event | Its data |
| --- | --- |
| `snapshot` | [`ForecastSnapshot`](#forecastsnapshot) |

## `GET /forecast/tracks`

The extra forecast models. Up to four models to compare with. They never decide about watering.

| Status | What it says |
| --- | --- |
| `200` | One entry for each. List of [`TrackStatus`](api-routes-server.md#trackstatus). |

## `GET /forecast/window`

Some hours of a forecast, with their sums. For a question such as whether it rains this evening. Both ends are included. A track without a forecast answers with no hours.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `from` | integer | yes | The first hour, in Unix seconds. |
| `to` | integer | yes | The last hour, in Unix seconds; at most 48 hours after `from`. |
| `track` | string | no | `merged` for the forecast the app uses, or the id of an extra model. `merged` when left out. |

| Status | What it says |
| --- | --- |
| `200` | The hours and what they add up to. [`ForecastWindow`](#forecastwindow). |
| `400` | The range is reversed or longer than 48 hours. |
| `404` | There is no such track. |

## `GET /live/stream`

Weather, watering and forecast on one connection. The three events once each, then the one that changed. This is what the app listens to: a browser allows only a few connections to one server.

| Status | What it says |
| --- | --- |
| `200` | Events of three kinds. A stream of events. |

| Event | Its data |
| --- | --- |
| `forecast` | [`ForecastSnapshot`](#forecastsnapshot) |
| `irrigation` | [`IrrigationSnapshot`](api-routes-watering.md#irrigationsnapshot) |
| `weather` | [`WeatherSnapshot`](#weathersnapshot) |

## `GET /radar/frames/{provider}`

The radar pictures of a source. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `provider` | string | yes | The name of a radar source, such as `rainviewer`. |

| Status | What it says |
| --- | --- |
| `200` | The pictures there are. [`RadarFrames`](#radarframes). |
| `404` | There is no such source here, or this server keeps no pictures. |
| `502` | The source did not answer. |

## `GET /radar/precip`

The rain of the next two hours over a map. The configured Open-Meteo model gives the values. An answer can be some minutes old; the header `X-LocalSky-Fetched-Epoch` says when it was read.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `bbox` | string | yes | The corners of the map as `west,south,east,north`, in degrees. |

| Status | What it says |
| --- | --- |
| `200` | A frame for every 15 minutes. [`RainForecast`](#rainforecast). |
| `400` | `bbox` is not four numbers in order. |
| `502` | Open-Meteo did not answer. |

## `GET /radar/tiles`

Whether this server keeps radar pictures. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

| Status | What it says |
| --- | --- |
| `200` | The setting and the space used. [`RadarStore`](#radarstore). |

## `GET /radar/tiles/{provider}/{tile}`

One tile of a radar picture. A tile this server has not kept yet is fetched from the source first. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `provider` | string | yes | The name of a radar source. |
| `tile` | string | yes | The `path` of a frame, then `/{size}/{z}/{x}/{y}/2/1_1.png` with a size of 256 or 512. It keeps its slashes. |

| Status | What it says |
| --- | --- |
| `200` | The picture. `image/png` or `image/webp`. |
| `404` | There is no such tile, or this server keeps no pictures. |
| `429` | The source allows no more requests for now. |
| `502` | The source did not answer. |

## `GET /radar/tropical`

The tropical storms of the world. From the hurricane centers of the United States and Japan and the Joint Typhoon Warning Center. An agency that does not answer is marked in `sources`.

| Status | What it says |
| --- | --- |
| `200` | The storms. [`Storms`](#storms). |

## `GET /radar/windgrid`

The wind over a map. The configured Open-Meteo model gives the values. An answer can be some minutes old; the header `X-LocalSky-Fetched-Epoch` says when it was read.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `bbox` | string | yes | The corners of the map as `west,south,east,north`, in degrees. |

| Status | What it says |
| --- | --- |
| `200` | Two records, for the wind from the west and from the south, in m/s. List of [`WindRecord`](#windrecord). |
| `400` | `bbox` is not four numbers in order. |
| `502` | Open-Meteo did not answer. |

## `GET /snapshot`

The weather now.

| Status | What it says |
| --- | --- |
| `200` | The readings. [`WeatherSnapshot`](#weathersnapshot). |

## `GET /sources/openmeteo/models`

The forecast models to choose from.

| Status | What it says |
| --- | --- |
| `200` | The models at Open-Meteo that LocalSky knows. List of [`ForecastModel`](#forecastmodel). |

## `GET /stream`

The weather now, again with every change. One event at once, then one with every change and at least every 30 seconds. A comment line keeps a quiet connection open.

| Status | What it says |
| --- | --- |
| `200` | Weather events. A stream of events. |

| Event | Its data |
| --- | --- |
| `snapshot` | [`WeatherSnapshot`](#weathersnapshot) |

## `GET /weather/history`

The recorded weather of the last hours.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `hours` | integer | no | How far back, 1 to 168. |

| Status | What it says |
| --- | --- |
| `200` | One list for each reading. [`WeatherHistory`](#weatherhistory). |

## `GET /weather/readings`

What one source last sent. To see whether a new sensor arrives and under which name. An unknown id answers with an empty list.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `source` | string | yes | The id of a source. |

| Status | What it says |
| --- | --- |
| `200` | The newest value of each reading, newest first. List of [`SourceReading`](#sourcereading). |

## Fields

The types the routes above take and answer with.

### `ArchivePage`

A page of kept forecasts, ordered by the hour they are for and then by when they were read.

| Field | Type | What it is |
| --- | --- | --- |
| `rows` | list of [`ArchiveRow`](#archiverow) |  |
| `next_cursor` | string or null | For the next page; null on the last one. |

### `ArchiveRow`

| Field | Type | What it is |
| --- | --- | --- |
| `track` | string |  |
| `provider` | string | Where the forecast came from, as people read it. |
| `model` | string or null |  |
| `target_epoch` | integer | The hour the forecast is for. |
| `lead_h` | integer | How many hours ahead it was made. |
| `pop_pct` | integer or null | The chance of rain. |
| `precip_in` | number or null |  |
| `fetched_at` | integer | When it was read. |

### `ForecastBias`

How the forecast rain compared with the rain that fell, month by month.

| Field | Type | What it is |
| --- | --- | --- |
| `current_month_multiplier` | number | What to multiply the forecast rain with this month. |
| `current_month` | integer |  |
| `min_observations_required` | integer | Below this many compared days a month's multiplier stays 1. |
| `window_days` | integer | How far back the comparison goes. |
| `months` | list of [`ForecastBiasMonth`](#forecastbiasmonth) |  |

### `ForecastBiasMonth`

One month of the year, 1 to 12.

| Field | Type | What it is |
| --- | --- | --- |
| `month` | integer |  |
| `multiplier` | number | Below 1 when the forecast promised more rain than fell. |
| `samples` | integer | How many days were compared. |
| `description` | string | The same as a sentence. |

### `ForecastSnapshot`

The forecast the app and the watering use.

| Field | Type | What it is |
| --- | --- | --- |
| `last_refresh_epoch` | integer | When it was last read; 0 when it was not. |
| `source_reachable` | boolean | The last attempt to read it worked. |
| `source_label` | string | Where it came from, as people read it. |
| `source_is_backup` | boolean | A source with a lower priority stands in for the first one. |
| `timezone` | string | The time zone of the days. |
| `daily` | list of [`ForecastDay`](#forecastday) | Today and the days after it. |
| `past_daily` | list of [`ForecastDay`](#forecastday) | The days before today, oldest first, where the provider has them. |
| `hourly` | list of [`ForecastHour`](#forecasthour) | This hour and the hours after it. |

### `ForecastDay`

One day of the forecast.

| Field | Type | What it is |
| --- | --- | --- |
| `time_epoch` | integer | A moment inside the day. It names the day and is not a time to count with. |
| `weather_code` | integer | The kind of weather as a WMO code. |
| `temp_max_f` | number or null | The highest temperature. |
| `temp_min_f` | number or null | The lowest temperature. |
| `humidity_pct` | integer or null | The humidity in the warmest hour. |
| `precip_sum_in` | number or null | Rain and melted snow. |
| `precip_probability_max` | integer or null | The highest chance of rain of any hour. |
| `wind_max_mph` | number or null | The strongest steady wind. |
| `wind_gust_max_mph` | number | The strongest gust; 0 when the provider does not say. |
| `uv_index_max` | number or null | The highest UV index. |
| `sunrise_epoch` | integer |  |
| `sunset_epoch` | integer |  |
| `precip_hours` | number | Hours with rain; 0 when the provider does not say. |
| `rain_sum_in` | number | The part of it that is steady rain; 0 when the provider does not say. |
| `showers_sum_in` | number | The part of it that is showers; 0 when the provider does not say. |
| `snowfall_sum_in` | number | Snow; 0 when the provider does not say. |
| `sunshine_s` | number | Sunshine in seconds; 0 when the provider does not say. |
| `apparent_temp_max_f` | number | The highest temperature it feels like; 0 when the provider does not say. |
| `cape_max_jkg` | number | The energy for thunderstorms; 0 when the provider does not say. |
| `et0_in` | number | The water a reference lawn loses (ET0). See `et0_reported`. |
| `et0_reported` | boolean | A 0 in `et0_in` is a real 0, not an unknown. |
| `solar_rad_mj_m2_day` | number | The sunlight of the day; 0 when the provider does not say. |
| `wind_mean_2m_ms` | number or null | The average wind 2 m above the ground. |
| `humidity_mean_pct` | number or null | The average humidity. |

### `ForecastHour`

One hour of the forecast.

| Field | Type | What it is |
| --- | --- | --- |
| `time_epoch` | integer | When the hour starts. |
| `weather_code` | integer | The kind of weather as a WMO code. |
| `temp_f` | number or null | Air temperature. |
| `apparent_temp_f` | number | What it feels like. |
| `precip_in` | number or null | Rain and melted snow in this hour. |
| `precip_probability` | integer or null | The chance of rain. |
| `wind_mph` | number or null | Wind. |
| `wind_dir_deg` | integer | Where the wind comes from; 0 is north. |
| `humidity_pct` | integer or null | Relative humidity. |
| `cloud_cover_pct` | integer or null | How much of the sky is covered. |
| `et0_in` | number | The water a reference lawn loses (ET0). See `et0_reported`. |
| `et0_reported` | boolean | A 0 in `et0_in` is a real 0, not an unknown. |
| `vpd_kpa` | number | How strongly the air dries plants; 0 when the provider does not say. |
| `soil_moisture_3_9_vwc` | number | The model's soil moisture 3 to 9 cm deep, as a share of the volume; 0 when the provider does not say. |
| `soil_moisture_9_27_vwc` | number | The same 9 to 27 cm deep. |
| `soil_temp_6cm_f` | number | The model's soil temperature 6 cm deep; 0 when the provider does not say. |
| `wind_gusts_mph` | number | Gusts; 0 when the provider does not say. |
| `snowfall_in` | number | Snow; 0 when the provider does not say. |
| `snow_depth_ft` | number | Snow on the ground; 0 when the provider does not say. |
| `freezing_level_ft` | number | How high above the sea it freezes; 0 when the provider does not say. |
| `visibility_ft` | number | How far one can see; 0 when the provider does not say. |
| `pressure_msl_hpa` | number | Air pressure at sea level; 0 when the provider does not say. |
| `wet_bulb_f` | number | Wet-bulb temperature; 0 when the provider does not say. |

### `ForecastWindow`

The hours asked for, and what they add up to. A sum or extreme is null when an hour it needs is missing.

| Field | Type | What it is |
| --- | --- | --- |
| `track` | string | The track that was asked for. |
| `model` | string or null | The model at Open-Meteo; null for `merged`. |
| `provider_label` | string | Where the forecast came from, as people read it. |
| `fetched_at` | integer or null | When it was read; null when it was not. |
| `age_s` | integer or null | How old it is. |
| `from` | integer |  |
| `to` | integer |  |
| `hours` | integer | How many hours are here. |
| `expected_hours` | integer | How many hours the range has. |
| `complete` | boolean | Every hour of the range is here. |
| `precipitation_hours` | integer | How many of them say how much rain. |
| `probability_hours` | integer | How many of them say the chance of rain. |
| `temperature_hours` | integer | How many of them say the temperature. |
| `pop_max_pct` | integer or null | The highest chance of rain. From 0 to 100. |
| `precip_max_in` | number or null | The most rain in one hour. |
| `precip_sum_in` | number or null | All the rain. |
| `temp_max_f` | number or null |  |
| `temp_min_f` | number or null |  |
| `hourly` | list of [`WindowHour`](#windowhour) |  |

### `WindowHour`

One hour. Rain at a time falls in the hour that starts then.

| Field | Type | What it is |
| --- | --- | --- |
| `time_epoch` | integer |  |
| `temp_f` | number or null |  |
| `precip_in` | number or null |  |
| `precip_probability` | integer or null | The chance of rain. From 0 to 100. |

### `WeatherSnapshot`

The weather now, each reading from the best source that has it. A source that goes quiet leaves its last reading here: the ages are in the `_epoch` fields.

| Field | Type | What it is |
| --- | --- | --- |
| `last_packet_epoch` | integer | When a source last sent something; 0 when none has. |
| `air_temp_f` | number or null | Air temperature. |
| `feels_like_f` | number or null | What the air feels like, from humidity in the heat and wind in the cold. |
| `dew_point_f` | number or null | Dew point. |
| `wet_bulb_f` | number or null | Wet-bulb temperature, an estimate for sea level. |
| `rh_pct` | number or null | Relative humidity. |
| `pressure_inhg` | number or null | Air pressure. |
| `pressure_trend_inhg` | list of (integer, number) | The pressure of the last hours, as pairs of time and value. |
| `wind_lull_mph` | number or null | The lowest wind of the last interval. |
| `wind_avg_mph` | number or null | The average wind of the last interval. |
| `wind_gust_mph` | number or null | The strongest gust of the last interval. |
| `wind_dir_deg` | number or null | Where the wind comes from; 0 is north. |
| `rapid_wind_mph` | number or null | The wind this moment, from a station that sends it every few seconds. |
| `rapid_wind_dir` | number or null | Where that wind comes from. |
| `illuminance_lx` | number or null | Brightness. |
| `uv_index` | number or null | UV index. |
| `solar_w_m2` | number or null | Sunlight. |
| `rain_in_last_min` | number or null | Rain of the last minute. |
| `rain_in_today` | number or null | Rain since midnight. |
| `rain_intensity_in_hr` | number or null | How hard it rains. |
| `et0_today` | number or null | The water a reference lawn loses today, in mm (ET0). |
| `flow_gpm` | number or null | Water flowing now, from a flow meter. |
| `flow_total_gal_today` | number or null | Water that flowed today. |
| `pop_pct` | number or null | The chance of rain in the current hour of the forecast. |
| `leaf_wetness_pct` | number or null | How wet a leaf sensor is. |
| `precip_type` | integer | 0 none, 1 rain, 2 hail. One of `0`, `1`, `2`. |
| `lightning_count_last_min` | integer | Lightning strikes of the last minute. |
| `lightning_strikes_last_hour` | integer | Lightning strikes of the last hour. |
| `lightning_recent` | list of [`StrikeEvent`](#strikeevent) | Those strikes, one by one. |
| `lightning_avg_dist_mi` | number or null | How far the strikes of the last interval were, on average; null without a strike. |
| `last_strike_distance_mi` | number or null | How far the last strike was; null when the last hour had none. |
| `last_strike_epoch` | integer or null | When it was. |
| `battery_v` | number or null | The battery of the station. |
| `battery_pct` | number or null | The battery of the station. |
| `station_serial` | string | The serial number of a Tempest station; empty without one. |
| `hub_serial` | string | The serial number of its hub. |
| `source_label` | string | The source most of these readings come from; empty before the first. |
| `owner_priority` | integer | The priority of that source. |
| `air_temp_live_epoch` | integer | When a station on site last gave the air temperature; 0 when none has. |
| `wind_live_epoch` | integer | The same for the wind. |
| `rh_live_epoch` | integer | The same for the humidity. |
| `rain_live_epoch` | integer | The same for the rain that falls now. |
| `has_live_station` | boolean | A weather station on site sends readings now. |
| `rain_today_suspect_source` | string or null | A source whose rain of the day went down before midnight; null when none did. |
| `rain_today_suspect_epoch` | integer or null | When it first did today. |
| `cloud_cover_pct` | number or null | How much of the sky is covered, from the source that says so. |
| `visibility_mi` | number or null | How far one can see. |
| `sky` | [`Sky`](#sky) or null | The sky as one condition; null when there is nothing to judge it by. |
| `station_configured` | boolean or null | A weather station is set up, sending or not. Absent before setup. Not always there. |

### `StrikeEvent`

A lightning strike.

| Field | Type | What it is |
| --- | --- | --- |
| `time_epoch` | integer |  |
| `distance_km` | number |  |
| `energy` | integer | The strength the station gives, a number without a unit. |
| `source` | string | The network that saw it: `tempest` or `blitzortung`. |
| `id` | integer | The same strike has the same id. Not always there. |
| `lat` | number or null | Where it struck, from a network that knows. Not always there. |
| `lon` | number or null | Not always there. |

### `Sky`

The sky, judged from every fresh reading, the sun and the forecast of this hour.

| Field | Type | What it is |
| --- | --- | --- |
| `condition` | [`SkyCondition`](#skycondition) | The one word for it. |
| `phase` | [`SunPhase`](#sunphase) or null | Where the sun is; null without a location. |
| `is_day` | boolean or null | The sun is up; null without a location. |
| `cloud_cover_pct` | integer or null | The cloud cover the answer rests on, in percent; null when there is none, as when only sunlight is measured. From 0 to 100. |
| `cover_basis` | [`SkyBasis`](#skybasis) | What the cloud cover comes from. |
| `precipitating` | boolean | A gauge or radar measures rain, snow or hail now. |
| `windy` | boolean | At least 20 mph of wind or gusts of 30 mph. |
| `at_epoch` | integer | When it was judged. |

### `SkyCondition`

The sky in one word. Later versions can have more of them.

| Value | What it means |
| --- | --- |
| `clear` |  |
| `mostly_clear` |  |
| `partly_cloudy` |  |
| `mostly_cloudy` |  |
| `overcast` |  |
| `fog` |  |
| `light_rain` |  |
| `rain` |  |
| `heavy_rain` |  |
| `snow` |  |
| `wintry_mix` |  |
| `hail` |  |
| `thunderstorm` |  |
| `low_visibility` | One cannot see far; fog, smoke or dust can be the cause. |
| `unknown` | Nothing says what the sky does. |

### `SkyBasis`

What the cloud cover comes from.

| Value | What it means |
| --- | --- |
| `measured_sunlight` | The sunlight a station measures, compared with a clear sky. |
| `observation` | A sensor, or the report of a weather station nearby. |
| `model` | A weather model, for now. |
| `forecast` | The forecast of this hour. |
| `none` | Nothing. |

### `SunPhase`

Where the sun is.

| Value | What it means |
| --- | --- |
| `day` |  |
| `night` |  |
| `dawn` | Low, and rising. |
| `dusk` | Low, and setting. |

### `RadarFrames`

A list of radar pictures, in the form of RainViewer's list.

| Field | Type | What it is |
| --- | --- | --- |
| `version` | string |  |
| `generated` | integer | When the source made the list. |
| `host` | string | Where the tiles are. |
| `radar` | [`RadarFrameLists`](#radarframelists) |  |

### `RadarFrameLists`

| Field | Type | What it is |
| --- | --- | --- |
| `past` | list of [`RadarFrame`](#radarframe) | What was measured, oldest first. |
| `nowcast` | list of [`RadarFrame`](#radarframe) | What the source expects next; empty where it gives none. |

### `RadarFrame`

| Field | Type | What it is |
| --- | --- | --- |
| `time` | integer |  |
| `path` | string |  |

### `RainForecast`

The rain of the next two hours on a grid of the map.

| Field | Type | What it is |
| --- | --- | --- |
| `bounds` | [`MapBounds`](#mapbounds) |  |
| `rows` | integer |  |
| `cols` | integer |  |
| `interval_min` | integer | The time from one frame to the next. |
| `max_mm` | number | The most rain at any point in any frame. |
| `frames` | list of [`RainFrame`](#rainframe) |  |

### `MapBounds`

The edges of the grid, in degrees.

| Field | Type | What it is |
| --- | --- | --- |
| `north` | number |  |
| `south` | number |  |
| `west` | number |  |
| `east` | number |  |

### `RainFrame`

The rain that falls in the 15 minutes from `time`.

| Field | Type | What it is |
| --- | --- | --- |
| `time` | integer |  |
| `lead_min` | integer | How far ahead that is. |
| `values` | list of number or null | Row by row from the northwest corner, in mm; null at a point without a value. |

### `RadarStore`

| Field | Type | What it is |
| --- | --- | --- |
| `keep` | boolean | This server keeps radar pictures for the devices at home. |
| `kept_bytes` | integer or null | How much it has kept; null where it has no folder for them. |

### `Storms`

The storms as a GeoJSON collection.

| Field | Type | What it is |
| --- | --- | --- |
| `type` | string |  |
| `features` | list of [`StormFeature`](#stormfeature) |  |
| `sources` | list of [`StormAgency`](#stormagency) | Whether each agency answered; no storms and `ok` false means unknown. |
| `generated_at` | string | ISO 8601. |

### `StormFeature`

A place or a line on the map that belongs to a storm.

| Field | Type | What it is |
| --- | --- | --- |
| `type` | string |  |
| `geometry` | any value | A GeoJSON geometry; coordinates are longitude, latitude. |
| `properties` | [`StormProps`](#stormprops) |  |

### `StormProps`

What is known about the storm.

| Field | Type | What it is |
| --- | --- | --- |
| `kind` | string | What this feature shows. One of `position`, `track`, `forecast_track`, `cone`. |
| `id` | string | The agency's name for the storm. |
| `name` | string |  |
| `term` | string | What such a storm is called there, such as `Typhoon`. |
| `agency` | string | Who issued it. |
| `basin` | string | The part of the ocean. |
| `classification` | string or null | The class in the agency's own letters, such as `HU`. |
| `intensity_kt` | number or null | The strongest wind. |
| `pressure_mb` | number or null |  |
| `movement` | string or null | Where it moves, as text. |
| `updated` | string or null | When the agency issued it, ISO 8601. |

### `StormAgency`

Whether an agency answered.

| Field | Type | What it is |
| --- | --- | --- |
| `agency` | string |  |
| `ok` | boolean |  |
| `storms` | integer | How many storms it reported. |

### `WindRecord`

One of the two directions of the wind, on a grid.

| Field | Type | What it is |
| --- | --- | --- |
| `header` | [`WindHeader`](#windheader) |  |
| `data` | list of number or null | Row by row from the northwest corner; null at a point without a value. |

### `WindHeader`

What the numbers of one record are and where they lie, in the form of grib2json. leaflet-velocity keys off parameterCategory + parameterNumber (2,2 = U; 2,3 = V) and reads the grid geometry from the header; serde renames everything to the camelCase keys the plugin parses.

| Field | Type | What it is |
| --- | --- | --- |
| `parameterCategory` | integer |  |
| `parameterNumber` | integer | 2 is the wind from west to east, 3 from south to north. |
| `parameterUnit` | string |  |
| `parameterNumberName` | string |  |
| `nx` | integer |  |
| `ny` | integer |  |
| `lo1` | number | The west edge. |
| `la1` | number | The north edge. |
| `lo2` | number | The east edge. |
| `la2` | number | The south edge. |
| `dx` | number |  |
| `dy` | number |  |
| `refTime` | string | The hour the wind is for. |
| `forecastTime` | integer |  |

### `ForecastModel`

A forecast model you can choose for Open-Meteo.

| Field | Type | What it is |
| --- | --- | --- |
| `id` | string | The name for the configuration. |
| `label` | string | The name people read. |
| `agency` | string | Who makes it. |
| `region` | string | Where it works. |

### `WeatherHistory`

The recorded readings, oldest first, one list for each. The lists have no times and can differ in length.

| Field | Type | What it is |
| --- | --- | --- |
| `air_temp_f` | list of number |  |
| `rh_pct` | list of number |  |
| `wind_avg_mph` | list of number |  |
| `pressure_inhg` | list of number |  |
| `solar_w_m2` | list of number |  |
| `uv_index` | list of number |  |

### `SourceReading`

| Field | Type | What it is |
| --- | --- | --- |
| `key` | string | What was measured, with its unit, such as `air_temp_f`. |
| `value` | number |  |
| `age_s` | integer | How old the reading is. |
