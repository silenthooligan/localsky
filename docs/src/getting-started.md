# Install with Docker

LocalSky runs on a computer in your home that stays on. This page installs it with Docker. When it runs, a wizard asks for the rest.

| Your computer | What to do |
|---|---|
| A Linux server, a NAS, or a 64-bit Raspberry Pi | Follow this page |
| Home Assistant OS | [Install the LocalSky app](home-assistant-app.md) |
| Windows or macOS | Docker with Linux containers; read [Networking for local devices](#networking-for-local-devices) first |
| None yet, just looking | [Open the live demo](https://demo.localsky.io) |

The image runs on **amd64** and **arm64**.

## Install

1. Run this command on the computer that will host LocalSky. If you have a Tempest weather station, use the command under [Networking for local devices](#networking-for-local-devices) instead.

    ```sh
    docker run -d \
      --name localsky \
      --restart unless-stopped \
      -p 8090:8090 \
      -v localsky-data:/data \
      ghcr.io/silenthooligan/localsky:latest
    ```

2. Open **http://localhost:8090** on that computer, or **http://YOUR_SERVER:8090** from another device.
3. The setup wizard opens. [Follow it](setup-wizard.md) and press <kbd>Save and finish</kbd> on the last step.
4. [Water your first zone](first-zone.md).

> [!WARNING]
> Keep the volume `localsky-data`. Your settings and your history are in it, and it survives updates. A folder on the host works too.

## Networking for local devices

A **Tempest hub** broadcasts its readings on your home network. Docker's normal network does not pass broadcasts on, so on Linux use host networking:

```sh
docker run -d \
  --name localsky \
  --restart unless-stopped \
  --network host \
  -v localsky-data:/data \
  ghcr.io/silenthooligan/localsky:latest
```

Use one of the two commands, not both. With host networking LocalSky takes port 8090 on the host itself, so there is no `-p` option. Publishing `50222:50222/udp` is not enough for a Tempest hub.

An **Ecowitt gateway** or an **OpenSprinkler** needs none of this. <kbd>Scan my network</kbd> finds them when you open LocalSky by your server's address (`http://10.0.0.20:8090`, not `localhost`), because it searches the network you came from.

Docker Desktop on Windows and macOS, and some virtual networks, block discovery and broadcasts. Then type the device's address yourself, use the readings Home Assistant already has, or run LocalSky on a Linux computer on the same network as the station.

[Connect a weather station](sensors.md) · [Use Home Assistant's weather sensors](home-assistant.md#use-home-assistant-weather-sensors)

## Check where the image came from

Nobody has to do this. Since version 1.2.5, GitHub signs which source code each published image was built from, and the image carries a list of the packages in it. These commands show both; the first needs [GitHub's command line tool](https://cli.github.com), signed in, the second Docker alone:

```sh
gh attestation verify oci://ghcr.io/silenthooligan/localsky:latest --repo silenthooligan/localsky
docker buildx imagetools inspect ghcr.io/silenthooligan/localsky:latest \
  --format '{{ range (index .SBOM "linux/amd64").SPDX.packages }}{{ .name }} {{ .versionInfo }}{{ println }}{{ end }}'
```

The first ends with an error if the image did not come from LocalSky's own release.

## Try a demo on your own computer

The [public demo](https://demo.localsky.io) needs no installation. To run one yourself:

```sh
docker run -d \
  --name localsky-demo \
  -p 8091:8090 \
  -e LOCALSKY_DEMO=1 \
  ghcr.io/silenthooligan/localsky:latest
```

Open **http://localhost:8091**. Its readings are made up. Do not give it your real data volume.
