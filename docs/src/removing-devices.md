# Removing a device

You can switch a device off and keep its settings, or remove it. Removing works at once, and you can undo it.

## Switch it off, or remove it

1. Open <kbd>Settings</kbd>, **Devices**, **Your devices**.
2. To pause it, turn off the switch in its row. LocalSky stops using it and keeps its settings.
3. To remove it, press <kbd>Remove</kbd>.
4. A controller that is watering finishes that run first. If LocalSky asks for a restart, the controller has not confirmed that its valves are closed: press <kbd>Restart now</kbd>.

A controller that is off does not water its zones. A soil probe that you remove no longer holds its zone: the zone then plans from the weather and the soil.

## Undo

The notice after a removal has <kbd>Undo</kbd> for a few seconds, on every page. It puts the device back with its password, its place in the order of sources and its probes.

Too late? Go back to an [earlier version of the settings](backup-restore.md#i-broke-my-config-and-the-ui-still-loads), or add the device again. For a probe, see below.

## Remove a soil probe

1. Open <kbd>Settings</kbd>, **Sensors**. The menu's **Sensors** page works too: open the probe there.
2. Press <kbd>Remove probe</kbd>.

The probe leaves its zone and the lists at once. Two minutes later LocalSky deletes its readings.

To get it back later, open Settings, **Sensors**. Under **Removed probes**, press <kbd>Show again</kbd>, then choose the zone of the probe. A probe that no longer sends anything is not in that list.

## Free the Tempest port for another program

Only one program on a computer can listen to a Tempest hub in the usual way. To give the port to another one, for example Home Assistant's WeatherFlow integration:

1. In LocalSky, switch off or remove the Tempest source. LocalSky lets go of port **50222** within 15 seconds.
2. Reload the integration in Home Assistant if it had failed.

LocalSky can then [take its readings from Home Assistant](migrating-from-ha.md#keeping-weatherflow-in-home-assistant). On two different computers, both can listen at the same time.

## Also remove it from the device itself

LocalSky can forget a device, but it can seldom delete it at its source.

| Device | In LocalSky | At the source |
|---|---|---|
| Probes on an Ecowitt gateway | Removed | Also removed, if LocalSky has the gateway's login. Otherwise remove it in the gateway's own page. |
| Home Assistant sensors | Removed | Delete the entity in Home Assistant. |
| MQTT sensors | Removed | The device that sends keeps sending. |
| Zones of a cloud controller | Removed | Delete the zone in the maker's app. |
| OpenSprinkler stations | Removed | The station stays on the controller. |

### Let LocalSky remove probes from an Ecowitt gateway

Reading the probes needs no login. Removing them on the gateway does. Add the login of the gateway's web page to its source in the [configuration file](configuration.md):

```toml
[[sources]]
id = "ecowitt_gw"
[sources.config]
host = "192.0.2.12"
username = "admin"
password = "your-gateway-password"
```

If the gateway does not answer when its turn comes, the probe stays under **Removed probes** and the log says why. If LocalSky restarts within the two minutes, the probe stays on the gateway.
