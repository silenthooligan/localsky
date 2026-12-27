# Weather and forecasts

All paths below use `/api/v1`. Responses use field-named units, regardless of display preferences. The parameters and fields of each route are under [Weather routes](api-routes-weather.md); this page says how to read them.

## Current weather

**GET /snapshot** returns the [current weather snapshot](api-routes-weather.md#weathersnapshot). Its name predates the source bus; readings can come from sources other than Tempest.

The legacy numeric fields require their validity context. Check `air_temp_live_epoch`, `wind_live_epoch`, `rh_live_epoch`, and `rain_live_epoch` where applicable. `last_packet_epoch` alone does not establish freshness for every field.

`sky` is evaluated from fresh readings whenever a snapshot is served. The live stream also refreshes it every 30 seconds and when forecasts change, so day/night and expired evidence update even when sensors are silent. Day and night use NOAA/Meeus solar position at the configured location, including polar day/night. Sunrise scheduling uses the configured local date, including date-line and fractional-hour zones.

Sky cover prefers a station's cloud report, then a qualitative estimate from measured sunlight, then a provider's current model, then a forecast hour fetched within the last six hours. Sunlight is compared with the Haurwitz clear-sky model; shade, aerosols and sensor placement affect that estimate. It is not a cloud-fraction measurement. Missing or unrecognized provider codes remain unknown.

Precipitation requires a fresh gauge/radar/hail reading, not a forecast chance. Rain rates may represent an observation interval rather than an instantaneous measurement. A surface temperature alone cannot establish snow, sleet or freezing rain, so the classifier does not infer those types. `thunderstorm` requires a strike within 10 miles (16 km) and the last 15 minutes; future-dated or unlocated strikes do not establish a nearby storm. Low visibility alone is `low_visibility`, because fog, smoke and dust can all reduce it.

The fields of `sky` are under [`Sky`](api-routes-weather.md#sky). Clients should tolerate a new `condition`. `phase` is `dawn` or `dusk` while the sun is above the horizon but low. `windy` means a sustained wind of at least 20 mph or gusts of at least 30 mph.

`rain_today_suspect_source` names a source whose daily rain total went down within the day, and `rain_today_suspect_epoch` is when that first happened. LocalSky keeps the higher total. Both are null otherwise. [Gauges that reset at a set time](sources.md#a-gauge-that-resets-at-a-set-time).

A reading no source has ever reported is `null`, never 0: a site without a barometer has `"pressure_inhg": null`. Zero is a reported zero. Only the unversioned `/api/snapshot` and `/api/stream` still send 0 for it, for pages opened before LocalSky 1.2.3. A source that goes quiet leaves its last value in place, and `current_weather` below says how old that is.

`cloud_cover_pct` and `visibility_mi` on the snapshot are the current values from whichever source reports them (a sky sensor, a station report or a model's analysis), null when none does.

`feels_like_f` uses the NWS heat-index eligibility check and humidity corrections, or wind chill at/below 50°F with wind above 3 mph. Otherwise it uses air temperature. `wet_bulb_f` is a Stull sea-level estimate, not a WBGT heat-stress measurement: it is unavailable outside -20 to 50°C and 5 to 100% RH, or in the cold/dry corner (below 0°C and 20% RH). Saturation gives the air temperature. These calculations require fresh inputs: missing humidity is not 0%, and missing wind cannot establish calm conditions for wind chill. A fresh reported `dew_point_f` is preferred; otherwise it is derived from fresh temperature and humidity. All three fields can be null; clients must preserve unavailable values.

References: [NOAA solar calculations](https://gml.noaa.gov/grad/solcalc/calcdetails.html), [Haurwitz model](https://pvlib-python.readthedocs.io/en/stable/reference/generated/pvlib.clearsky.haurwitz.html), [NWS heat index](https://www.wpc.ncep.noaa.gov/html/heatindex_equation.shtml), [Stull (2011)](https://doi.org/10.1175/JAMC-D-11-0143.1). Solar event times assume a standard horizon/refraction; local terrain and atmospheric conditions can shift observed sunrise and sunset.

The irrigation snapshot also exposes `current_weather` for selected temperature, humidity, and wind inputs. Each available sample includes its source, observation time, maximum age, whether it is measured, and the selection reason.

**GET /stream** sends weather snapshot events. [SSE guide](api-streams.md).

## Selected forecast

**GET /forecast/snapshot** returns the [selected forecast](api-routes-weather.md#forecastsnapshot). `last_refresh_epoch` is when the provider last answered, not when you asked.

Critical temperature, humidity, wind, rain, and probability fields can be null. Extended advisory fields have their own validity rules; do not treat every legacy zero as a measurement.

**GET /forecast/stream** sends forecast snapshots. **GET /forecast/bias** returns the learned forecast bias when enough observations exist.

## Forecast windows

**GET /forecast/window?track=merged&from=EPOCH&to=EPOCH**

`track` is `merged` or the id of a configured extra model. The range is at most 48 hours.

Both hourly timestamps are included. Rain at timestamp T covers **[T, T + 1 hour)**. To read three hours beginning at 13:00, select the timestamps 13:00 through 15:00.

The [answer](api-routes-weather.md#forecastwindow) names the provider and model, says how old the forecast is, and counts how many hours carry rain, a chance of rain and a temperature. Each summary is null if its required measurements or hourly coverage are incomplete.

A known track with no data returns 200 with zero hours and unavailable summaries. An unknown track returns 404. Invalid ranges return 400. Cached forecasts retain their original age.

## Extra models

**GET /forecast/tracks** lists configured extra models, fetch age, serving tier, and errors. Up to four extra models can be configured.

These tracks serve queries and comparisons. They do not replace current observations or the irrigation forecast. `merged` identifies the forecast selected for the main app.

[Configure forecast sources](forecast.md)

## Forecast archive

**GET /forecast/archive?track=merged&from=EPOCH&to=EPOCH**

Returns [one page of rows](api-routes-weather.md#get-forecastarchive). The range is at most 400 days. For the next page, send `next_cursor` as `cursor` and keep the other query parameters unchanged.

Rows are ordered by target hour and fetch time. With `Accept: text/csv`, missing numbers are blank and the next cursor is in `X-Next-Cursor`.

The archive retains received forecast issuances for 400 days. It cannot reconstruct forecasts from before recording began. Forecast rows are never measured rainfall.

[Quick start](api-quickstart.md) · [History and irrigation](api-irrigation.md)
