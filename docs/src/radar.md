# Radar

The map shows where it rains now, where it rained in the last while, and where it may rain next.

<figure><a href="img/radar.png"><img src="img/radar.png" alt="The radar map around the home with rain areas and the Layers button"></a><figcaption>The radar on the Weather page. The line under the map says how old the picture is.</figcaption></figure>

## Read the map

1. Look at the time under the map first. The newest picture is marked **now** while it is at most 20 minutes old. After that you see its age.
2. The marks along the lower edge are the pictures of the loop. The tallest is the one on screen. A dashed mark is a forecast.
3. Press **Layers** to switch things on and off: rain, alerts, storms, lightning, wind. Your choice stays in this browser.

A map without rain can also mean that the radar has no picture there. The map is not a rain gauge: LocalSky decides on [your sources](sources.md), not on these pictures.

If the line says that some radar tiles did not load, wait. LocalSky tries again by itself. After a big zoom it can take a few minutes until the whole loop is back.

## Choose what the map shows

1. Open <kbd>Settings</kbd>, **Radar**.
2. Under **When the map opens**, choose the layers a new browser starts with.
3. Under **Radar sources**, keep **Recommended**, which follows your location. **Custom** offers only the sources you switch on.

| Source | Covers |
|---|---|
| LibreWXR | Animated radar in the regions it supports, with a short look ahead |
| RainViewer | Animated radar in many countries |
| Bureau of Meteorology | Animated radar in Australia, near its radars |
| IEM NEXRAD, NOAA nowCOAST, NOAA MRMS | United States |
| Environment Canada GeoMet | Canada |
| DWD, FMI | Germany, Finland |

The map plays one animated source at a time. With LibreWXR and RainViewer both on, RainViewer steps in when LibreWXR does not answer.

## Pictures kept on your server

LocalSky fetches each radar picture once and shares it with every phone and screen at home. That keeps you within the limits of the radar services. The pictures take at most 200 MB and are not part of a backup.

To turn this off, use **Keep radar pictures on this server** under Settings, **Radar**. Each browser then asks the services itself, and the Australian radar is not available.

With sign-in off, only devices on your own network get pictures from your server. Behind a reverse proxy, name the proxy in [`trusted_proxies`](authentication.md#trusted-networks-and-proxies).

## Australia

If one of the Bureau of Meteorology's radars is within about 300 km of your home, its pictures are a second source.

- With **Recommended**, the map plays RainViewer and turns to the Bureau when RainViewer does not answer. The line under the map then says **via Bureau of Meteorology**. After half an hour it tries RainViewer first again.
- With **Custom**, switch on the Bureau alone and the map always plays it.
- There is a new picture every ten minutes. Far from the radars the map stays clear. That means no data, not a dry sky.

> [!WARNING]
> The Bureau makes these pictures available for your own use, not for passing on. Do not republish them, and do not open your LocalSky to the public with this source on.

[Forecast sources](forecast.md) · [What each provider offers](provider-matrix.md) · [Radar data for developers](api-devices.md#radar-map-data)
