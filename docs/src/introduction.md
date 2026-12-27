# Welcome to LocalSky

LocalSky waters a household's lawn and garden by the weather. It reads your weather station and the forecast, decides each morning whether the grass needs water and for how long, runs your sprinkler controller, and tells you why.

<figure>
<a href="img/irrigation.png"><img src="img/irrigation.png" alt="The Irrigation page: a Quick Run button, seven days with their weather and a watering decision each, and below them today's result and the rain so far." width="1200" height="760"></a>
<figcaption>The Irrigation page shows today's decision and the days ahead. The pictures in this guide come from the demo, whose yard is made up.</figcaption>
</figure>

## Where to go

<div class="ls-where">

- [Install LocalSky](getting-started.md)<br>
  Run it with Docker, or as an app on [Home Assistant OS](home-assistant-app.md).
- [Water your first zone](first-zone.md)<br>
  The first day: from a finished setup to water coming out of one zone.
- [Use it every day](daily-use.md)<br>
  Read what LocalSky decided for today and what comes next. [Colors and statuses](statuses.md) explains each word you see.
- [Watering did not run](did-not-run.md)<br>
  Find the reason by what the app shows you.
- [Pause, skip, vacation and winter](pause-and-skip.md)<br>
  Hold the water for a day or for a season, and start it again.
- [LocalSky on your phone](phone.md)<br>
  Put it on the home screen and let it notify you.

</div>

## Good to know

- LocalSky runs on a computer in your home. It needs no account and no subscription.
- Devices on your home network keep working without the internet. Online forecasts, radar and cloud controllers need it.
- No sprinklers? LocalSky also works for the weather alone.
- [Home Assistant](home-assistant.md) is optional. The two can share readings and controls.
- You can try the [demo](https://demo.localsky.io) first. It needs no installation.

This guide is for LocalSky {{LOCALSKY_VERSION}}. Your installation has its own copy at **/docs**, made for the version you run.

[Troubleshooting](troubleshooting.md) helps when something else is wrong. You can also read the [release notes](https://github.com/silenthooligan/localsky/releases) or [report a problem](https://github.com/silenthooligan/localsky/issues).
