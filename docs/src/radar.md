# Radar and maps

The map shows precipitation imagery and optional weather overlays around your configured location. Read the frame time and source before interpreting what is on screen.

## Use the layers drawer

Open **Layers** to enable imagery and overlays. Each layer provides its source and legend. Choices are saved in this browser.

Depending on coverage and available data, overlays include precipitation forecasts, US alerts, tropical cyclones, lightning, and wind flow. A blank or failed layer is not proof that no weather hazard exists.

## Automatic and custom providers

**Settings > Radar > Auto** selects providers based on location. **Custom** lets you choose providers explicitly and requires at least one selection.

| Provider family | Use |
|---|---|
| LibreWXR | Animated radar and available nowcast frames in supported regions. |
| RainViewer | Radar imagery where its network provides coverage. |
| Bureau of Meteorology | Animated radar around homes in Australia, behind RainViewer. |
| IEM NEXRAD and NOAA nowCOAST | US radar reflectivity layers. |
| NOAA MRMS | US radar rainfall estimates. |
| Environment Canada GeoMet | Canadian radar products. |
| DWD and FMI | Regional German and Finnish radar products. |

A provider listed in the menu may have no data outside its coverage. Selecting it does not extend that coverage.

## Past rain and future rain

Recent radar frames represent observations or estimates of precipitation. Frames beyond the present are labeled as forecasts. Where the imagery source supplies a nowcast, LocalSky can use it; other forecast frames can come from a modeled precipitation grid.

Map imagery is not a yard rain gauge. Use the source-aware readings and recorded history when investigating an irrigation decision.

## The radar loop

The animation plays the frames that have loaded. The marks along the lower edge of the map show the loop, one mark per frame: a mark grows once its frame has loaded, the tallest mark is the frame on screen, and a dashed mark is a forecast frame.

Radar sources limit how many map tiles one connection may request in a short time. LocalSky stays inside that limit. After you pan or zoom, the frame on screen follows the map at once and the rest of the loop returns over the next seconds. The first look at an area on a large screen, or many zooms in a row, can take a few minutes to fill the whole loop.

A source can still refuse tiles. The line under the map then says that some radar tiles did not load and that LocalSky is trying again. It waits and retries by itself; you do not need to reload the page.

The newest past frame is marked **now** while it is at most 20 minutes old. After that the line gives its age, such as 45 min ago. When the source does not answer, the line says that too, and the loop stays on the map until the source has new frames. Read the age before you take the picture for the current weather.

If one piece of the map keeps failing while the rest loads, the loop plays with that gap and LocalSky tries the piece again every few minutes. A frame the source no longer has is left out of the loop until the next list of frames arrives.

## Australia: the Bureau of Meteorology

If one of the Bureau of Meteorology's radars is within about 300 km of your home, LocalSky has a second animated source for you. The Bureau publishes a picture from each of its radars on its public file server. Your server fetches the pictures of the few radars around your home and draws the map from them, with one frame every ten minutes.

- With **Recommended**, the map plays RainViewer and turns to the Bureau when RainViewer does not answer or keeps refusing. The line under the map then says **via Bureau of Meteorology**. After half an hour it tries RainViewer first again.
- With **Custom**, switch on the Bureau alone and the map always plays it.
- The rain has the same colors as in the other sources. Farther out than the radars around your home can see, the map stays clear: that is no data, not a dry sky. A 256 km picture shows a pixel per kilometer, and past it the nearest radar's 512 km picture fills in at half that detail.
- The source needs [the pictures kept on your server](#radar-pictures-kept-on-your-server). With that switched off, or on the public demo, it is not offered.

The Bureau makes these pictures available for your own use, not for passing on. LocalSky therefore shows them only to the people who use your installation, always with the credit to the [Bureau of Meteorology](https://www.bom.gov.au/). Do not republish them, and do not open your installation to the public with this source on.

## Radar pictures kept on your server

LocalSky fetches each picture of the animated loop once and keeps it on your server. Every phone, tablet and wall display that opens the map gets it from there, so opening, panning and reloading the map does not use up the source's request limit.

- Only pictures of areas someone looked at are fetched. Nothing is loaded ahead.
- A picture of a past frame is kept until an hour after the frame has left the loop. A forecast picture, and one of the newest frame, is fetched again after a few minutes, because the source can still change it.
- The pictures are in the folder `radar-tiles` in the data folder, which holds at most 200 MB. They are not part of the built-in backup.
- With sign-in on, everyone who is signed in or on a trusted network gets pictures from the server; with sign-in off, only devices on your own network do, and any other browser asks the sources itself. Behind a reverse proxy, name the proxy in [`trusted_proxies`](authentication.md#trusted-networks-and-proxies), or LocalSky cannot tell your own devices from others.
- While a source does not answer your server, the loop goes on with the last frames it listed.
- If the data folder takes no more pictures, for example because the disk is full, your server stops handing them out and every map asks the sources itself. LocalSky tries the folder every five minutes and goes on by itself once it can write again. The log has one line when it stops and one when it goes on.
- If your server cannot deliver, the map asks the source directly and tries your server again after about ten minutes.

**Settings > Radar > Keep radar pictures on this server** turns this off and empties the folder. Each browser then asks the sources itself, and devices on the same internet connection share one allowance. The Bureau of Meteorology's radar is not offered then, because only your server can draw it. The public demo and an install without a data folder keep no pictures.

The regional layers and the base map always come straight from their sources.

## Household defaults

In Settings, Radar, the switches under **When the map opens** choose the first view for a new browser. Once someone changes layers on that device, its saved choices take precedence.

**Radar sources** decides what the map offers: **Recommended** follows your location, **Custom** offers the sources you switch on. The map animates one radar source at a time: with LibreWXR and RainViewer both on, it plays LibreWXR and keeps RainViewer as its backup. The backup plays when the first source does not answer, and for half an hour when it keeps refusing.

[Forecasts](forecast.md) · [Provider capabilities](provider-matrix.md)
