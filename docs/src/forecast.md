# Forecast sources

LocalSky uses one main forecast for the app and for the watering plan. It is put together from the weather services you switched on.

## Choose the main forecast

1. Open <kbd>Settings</kbd>, **Devices**, and choose **Reading priority**.
2. Choose the **Forecast provider**, or leave it on **Auto (follow the chain)**.

The choice is saved at once. The notice that confirms it has <kbd>Undo</kbd>. If your provider does not answer, another one fills in. If none has a usable forecast, automatic watering is skipped.

Over time LocalSky compares the forecast with your own readings and corrects errors that repeat. That does not make future rain certain.

<a id="forecast-tracks"></a>

## Extra forecast models

Keep a separate forecast for Home Assistant or another program. It does not change the main forecast or the watering.

1. Open <kbd>Settings</kbd>, **Devices**, **Weather services**, and go to **Extra forecast models** at the end.
2. Enter a **Short name** and choose a **Weather model** that covers your yard.
3. Press <kbd>Add model</kbd>.

You can add up to four. In the API they are called tracks.

Tracks refresh about every 30 minutes and retain their last successful data across restarts. A failed refresh leaves the original age visible. Changes take effect within about 15 seconds.

The API track `merged` always refers to the app's selected forecast.

## Query a time window

Use HA's [forecast-window action](home-assistant.md#forecast-window-action) or `GET /api/v1/forecast/window`.

Both bounds select hourly timestamps inclusively. To request the two hours beginning at 13:00 and 14:00, supply those two start times. Bounds can be at most 48 hours apart.

The result includes temperature, precipitation amount and probability, summaries, age, and coverage. Check the fields you need: `complete` establishes timestamp coverage, while a particular summary can still be null because its measurements are missing. Zero remains a reported zero.

[API quick start](api-quickstart.md) · [Window reference](api-weather.md)

## Compare forecasts with outcomes

LocalSky archives received hourly rain forecasts with their provider and fetch time. Earlier issuances remain available, so a later forecast does not replace what was known before a run.

The archive covers each issuance's next 48 hours, retains up to 400 days, and supports paged JSON or CSV. Collection begins when a supporting version is installed; it does not reconstruct earlier forecasts.

Use the archive for forecast evidence and measured-rain history for actual rainfall. Keep those two sources distinct.
