# Notifications

LocalSky can tell your phone or computer when it waters and, above all, when something is wrong. You choose what each device hears.

<figure><a href="img/notifications.png"><img src="img/notifications.png" alt="The Notifications page in Settings, with the choices for this device above the channels for the whole installation"></a><figcaption>Settings, Notifications. The upper part is for the device in your hand, the lower part for everyone.</figcaption></figure>

## Turn them on

Do this once on each phone and in each browser.

1. Open <kbd>Settings</kbd>, **Notifications**.
2. Press <kbd>Connect this device</kbd> and choose **Allow** when the browser asks.
3. Press <kbd>Send test notification</kbd>. A message titled **LocalSky test** arrives on this device only.
4. Choose what this device should tell you, and press <kbd>Save changes</kbd>.

You need a secure address (`https://`) for this. On an iPhone, first add LocalSky to the home screen. [LocalSky on your phone](phone.md)

## Choose what you hear

| Alert | You get it | At first |
|---|---|---|
| **Watering starts**, **Watering finishes** | When a zone starts, and when it ends with its run time | On |
| **Watering problems** | A run did not start, or the controller cannot be reached | On |
| **Urgent equipment alerts** | A valve may still be open, water flows with no zone running, or LocalSky stopped checking that valves close | On |
| **Soil sensor problems** | A probe stopped reporting or its readings became unreliable | On |
| **Forecast source offline** | The forecast stopped updating | On |
| **Watering configuration changes** | A run limit was raised, or a target was worked out for you | On |
| **Weekly tuning suggestions** | The weekly report has something to look at | Off |
| Weather alerts | Rain, wind, cold, heat or lightning at your own station | Off |
| **Daily watering outlook on this device** | One summary a day at the time you set | Off |

> [!WARNING]
> Keep **Urgent equipment alerts** on. It is the one worth walking outside for.

**Quiet hours** hold back the routine alerts, from 10 in the evening to 7 in the morning unless you change it. They count in the time zone of your LocalSky, not of a phone that travels. Alerts held back do not arrive later. Urgent ones come through, unless you turn off **Urgent alerts during quiet hours**.

To pause one device, turn off **Notifications on this device**. Your choices stay. <kbd>Disconnect</kbd> removes the device.

An alert about a valve waits up to a day for a phone that is off or has no signal; a notice that watering started is dropped after an hour.

## Stop watering from a notification

Some browsers show **Stop watering** on the alert. It stops the current run and the zones that were still waiting in a Quick Run. The phone must be able to reach your LocalSky for this. If it cannot, LocalSky says that the stop was not confirmed and opens the watering controls.

## Weather alerts

These use what your own station **measures**, never the forecast. They are not official warnings.

| Alert | Comes at | Can come again after |
|---|---|---|
| **Rain starts** | The station measures rain | The rain has stopped |
| **High wind** | Steady wind of 25 mph (40 km/h) | Wind down to 20 mph (32 km/h) |
| **Freezing temperature** | 32°F (0°C) or colder | 34°F (1°C) or warmer |
| **High temperature** | 95°F (35°C) or hotter | 90°F (32°C) or cooler |
| **Nearby lightning** | A strike within 10 miles (16 km) | 30 minutes without one |

There is at least an hour between two alerts of one kind. What already holds when you switch an alert on does not set it off, except nearby lightning.

## ntfy and Slack

These serve the whole household. They are under **The whole installation**.

1. For **ntfy**, enter the **Base URL** (`https://ntfy.sh` or your own server) and a **Topic**. Pick a topic nobody can guess: on the public server anyone who knows it can read it. An **Access token** is needed only if your server asks for one.
2. For **Slack**, paste the **Incoming webhook URL**.
3. Press <kbd>Send test notification</kbd> under the channel. You do not need to save first.
4. Press <kbd>Save changes</kbd>.

**Daily outlook for ntfy and Slack** sends these two one summary a day. Quiet hours and the choices of your phone do not apply to them. There is no email.

**Home Assistant over MQTT** on the same page is something else: it publishes LocalSky's readings for Home Assistant. See [Connect Home Assistant](home-assistant.md).

### Send a test notification

The result appears below the button: what to look for, or what went wrong and what to change. A code such as `LS_HTTP_401` is explained under [Error codes](source-errors.md).

The saved token belongs to the saved address. If you change the address, enter the token again. If the server answers with a redirect, the result names the address to use instead.

## When something does not work

| What you see | What to do |
|---|---|
| **This browser is blocking notifications from LocalSky.** | Only the browser can allow them, and it does not ask again. The page lists the steps for your browser. Then press <kbd>Connect this device</kbd>. |
| The browser's question was closed without an answer | Press <kbd>Connect this device</kbd> again and choose **Allow**. |
| Connected, but nothing arrives | Press <kbd>Send test notification</kbd>. If it says sent, look at the phone's own notification settings and at do-not-disturb. If it was refused, press <kbd>Disconnect</kbd> and connect again. |
| **This device is not connected** after a restore on another server | Press <kbd>Connect this device</kbd> once more. |
| An iPhone stays silent | Open LocalSky from its icon on the home screen, not in Safari. |
| **This LocalSky cannot send push alerts** | LocalSky cannot read or make its key. The log names the file. [Web Push keys](configuration.md#web-push-keys) |
| Nothing arrives on any device | Under **Push to phones and browsers**, is **Send push alerts** on? |

## Web Push

Alerts to phones and browsers travel through the push service of the browser's maker. LocalSky signs them with a key that it makes by itself the first time. There is nothing to set up. To use a key of your own, see [Web Push keys](configuration.md#web-push-keys).

## Your own certificate authority

For households that run their own servers. If your ntfy server or MQTT broker uses a certificate from an authority you run yourself, a test answers `LS_TLS_CERTIFICATE (unknown_issuer)`. Give LocalSky the authority's root certificate:

1. Save the root certificate as a PEM file, for example `my-ca.pem`. It may hold several certificates, but no private key.
2. Mount the file and name its path inside the container:

    ```yaml
    environment:
      - LOCALSKY_EXTRA_CA_CERTS=/certs/my-ca.pem
    volumes:
      - ./my-ca.pem:/certs/my-ca.pem:ro
    ```

3. Recreate the container (`docker compose up -d`), then send the test again.

Details and what to check if it still fails: [Trusted certificates](configuration.md#trusted-certificates)
