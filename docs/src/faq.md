# Questions and answers

## Do I need Home Assistant?

No. LocalSky has its own app and runs your sprinklers by itself. If you use Home Assistant, a companion integration can show LocalSky there. [Running without Home Assistant](standalone.md)

## Does it work without internet?

Partly. The app, your history, and the devices on your own network keep working. Forecasts, radar, cloud controllers and most phone alerts need the internet. Without a fresh forecast, LocalSky holds automatic watering after a few hours. [What happens during an outage](standalone.md#when-the-internet-is-down)

## Can I use it without sprinklers?

Yes. Choose **Weather only** in the setup wizard. You get the weather, the forecast, the radar and the history.

## Why did it not water today?

See [Watering did not run](did-not-run.md).

## Which Home Assistant repository do I install?

- [localsky-apps](https://github.com/silenthooligan/localsky-apps#readme) installs LocalSky itself on Home Assistant OS.
- [localsky-ha](https://github.com/silenthooligan/localsky-ha#readme) shows a running LocalSky in Home Assistant. It also works with LocalSky in Docker on another computer.

## Can Home Assistant keep its WeatherFlow integration?

Yes. LocalSky can take its readings from Home Assistant. For the rain sensor that reports the last minute, choose **Rain last minute (accumulate today)**. Minutes missed while Home Assistant is away cannot be recovered. [How to set it up](home-assistant.md#use-home-assistant-weather-sensors)

## Where is my data?

On your own computer, in LocalSky's data folder: settings, history and accounts. Keep a [backup](backup-restore.md) somewhere else.

## Does LocalSky send data about me?

LocalSky has no usage tracking and sends no crash reports. The services you switch on get what they need: a forecast service gets your location, a cloud controller gets its login. The check for new releases is optional. The public website and this guide on localsky.io have their own visitor statistics, separate from your installation.

## Can I run a second LocalSky?

Yes, with its own data folder and its own port. Let only one of them control the valves. Two at once would water on top of each other.

## What happens when I update?

Your settings and history stay. Make a backup first and read the release notes. [Updating](upgrading.md)

## What does this word mean?

See [Words used in this guide](glossary.md).
