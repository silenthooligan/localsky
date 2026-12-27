# Device routes

What is connected, and the addresses devices send their readings to.

Every address starts with `/api/v1`. [All routes](api-routes.md)

| Route | What it is for | Who may ask |
| --- | --- | --- |
| [`GET /devices`](#get-devices) | Everything that is connected | Signed in |
| [`GET /devices/discover`](#get-devicesdiscover) | Look for gateways on the home network | Signed in |
| [`POST /ingest/ecowitt`](#post-ingestecowitt) | Readings from an Ecowitt gateway | Everybody |
| [`POST /ingest/webhook/{id}`](#post-ingestwebhookid) | Readings from a device of your own | Everybody |
| [`GET /sensors/discovered`](#get-sensorsdiscovered) | Every sensor that has sent something | Signed in |
| [`GET /sensors/inventory`](#get-sensorsinventory) | The soil probes and flow meters | Signed in |
| [`GET /sensors/manifest`](#get-sensorsmanifest) | The entities for Home Assistant | Signed in |
| [`GET /sensors/soil`](#get-sensorssoil) | The soil probes to choose from | Signed in |
| [`POST /sensors/soil/remove`](#post-sensorssoilremove) | Remove a soil probe | Signed in or at home |

## `GET /devices`

Everything that is connected.

| Status | What it says |
| --- | --- |
| `200` | The devices, each with its sensors or zones. List of [`Device`](#device). |

## `GET /devices/discover`

Look for gateways on the home network. Takes some seconds. Only a caller who is signed in or at home makes LocalSky search.

| Status | What it says |
| --- | --- |
| `200` | The gateways that answered. List of [`FoundGateway`](#foundgateway). |

## `POST /ingest/ecowitt`

Readings from an Ecowitt gateway. Set this as the custom server of the gateway, in the Ecowitt form. The same is at `/ingest/ecowitt` without `/api/v1`. A gateway with a wrong shared secret gets the same answer, and nothing is recorded. When no reading appears, `/weather/readings` with the id of the source says what was recorded last and how old it is. Answers without signing in.

**Send** `application/x-www-form-urlencoded`. The form the gateway sends.

| Status | What it says |
| --- | --- |
| `200` | The form was received. No content. |
| `503` | No source of the kind `ecowitt_local` is configured. |

## `POST /ingest/webhook/{id}`

Readings from a device of your own. A source of the kind `http_webhook` says what is read from the JSON. The same is at `/ingest/webhook/{id}` without `/api/v1`. Answers without signing in.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `id` | string | yes | The id of the source. |
| `token` | string | no | The token of the source, unless the header `X-LocalSky-Token` has it. |

**Send** `application/json`. Any JSON.

| Status | What it says |
| --- | --- |
| `200` | The readings were taken. No content. |
| `404` | There is no such source. |
| `422` | Nothing could be read from it, or the token is wrong. |

## `GET /sensors/discovered`

Every sensor that has sent something.

| Status | What it says |
| --- | --- |
| `200` | The sensors, by what they measure. Object from name to list of [`FoundSensor`](#foundsensor). |

## `GET /sensors/inventory`

The soil probes and flow meters.

| Status | What it says |
| --- | --- |
| `200` | The probes and meters, with the zones that use them. [`SensorInventory`](#sensorinventory). |

## `GET /sensors/manifest`

The entities for Home Assistant. What the Home Assistant integration builds its entities from.

| Status | What it says |
| --- | --- |
| `200` | The entities. [`EntityManifest`](#entitymanifest). |

## `GET /sensors/soil`

The soil probes to choose from.

| Status | What it says |
| --- | --- |
| `200` | The probes. List of [`FoundSensor`](#foundsensor). |

## `POST /sensors/soil/remove`

Remove a soil probe. The zones forget it at once. Its recorded readings go two minutes later; until then `/config/put_back` undoes it. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`SoilProbeRemoval`](#soilproberemoval). The probe.

| Status | What it says |
| --- | --- |
| `200` | It is removed. [`SoilProbeRemoved`](#soilproberemoved). |
| `422` | The request cannot be read. |
| `503` | The configuration cannot be changed here. |

## Fields

The types the routes above take and answer with.

### `Device`

A gateway, station, controller or weather service, with what belongs to it.

| Field | Type | What it is |
| --- | --- | --- |
| `id` | string | `source:` or `controller:` and the id in the configuration. |
| `kind` | [`DeviceKind`](#devicekind) |  |
| `name` | string | The name people read. |
| `model` | string or null | The model, where it is known. |
| `identity` | string or null | The serial number or network address of the hardware, where it is known. |
| `origin` | [`DeviceOrigin`](#deviceorigin) | Whether LocalSky talks to it or Home Assistant does. |
| `source_id` | string or null | The id in the configuration. |
| `online` | boolean or null | A controller answers; null when that is not known, and for anything else. |
| `last_seen_epoch` | integer or null | When a controller that answers was last asked; null for anything else. |
| `also_in_ha` | boolean | Home Assistant has it too. |
| `enabled` | boolean or null | It is switched on in the configuration. |
| `source_kind` | string or null | The kind of source, as in the configuration. |
| `children` | list of [`DeviceChild`](#devicechild) | Its sensors or zones. |

### `DeviceChild`

A sensor or a zone.

| Field | Type | What it is |
| --- | --- | --- |
| `id` | string | The address of the sensor, or the slug of the zone. |
| `label` | string | The name people read. |

When `type` is `sensor`: A sensor capability/reading.

| Field | Type | What it is |
| --- | --- | --- |
| `role` | string |  |

When `type` is `zone`: An irrigation zone on a controller.

### `DeviceKind`

What kind of thing it is.

| Value | What it means |
| --- | --- |
| `weather_gateway` | A station or gateway at home. |
| `weather_cloud` | A weather service. |
| `irrigation_controller` | A sprinkler controller. |
| `ha_bridge` | Home Assistant. |
| `virtual` | Something that sends to LocalSky, such as MQTT or a webhook. |

### `DeviceOrigin`

Who talks to it.

| Value | What it means |
| --- | --- |
| `native` | LocalSky. |
| `home_assistant` | Home Assistant. |

### `FoundGateway`

A gateway on the home network.

| Field | Type | What it is |
| --- | --- | --- |
| `vendor` | string | Who makes it. |
| `mac` | string | The hardware address. |
| `ip` | string |  |
| `port` | integer | The port it answers on. |
| `model` | string | Model and firmware. |
| `suggested_host` | string | What to put into the configuration as `host`. |
| `soil_channels` | integer | How many soil probes it has. |

### `FoundSensor`

A sensor that has sent something.

| Field | Type | What it is |
| --- | --- | --- |
| `id` | string | Its address, for `soil_probes` of a zone. |
| `label` | string | The name people read. |
| `role` | string | What it measures: `soil`, `temperature`, `humidity`, `rain`, `wind`, `pressure` or `light`. |
| `source` | string | The id of its source, or `home_assistant`. |
| `current_pct` | number or null | The newest reading, in `unit`. |
| `unit` | string | The unit; empty when it is not known. |
| `age_s` | integer | How old the reading is. |

### `SensorInventory`

Every soil probe and flow meter, and the gateways they belong to.

| Field | Type | What it is |
| --- | --- | --- |
| `gateways` | list of [`SensorGateway`](#sensorgateway) |  |
| `soil` | list of [`SoilSensor`](#soilsensor) |  |
| `flow` | list of [`FlowSensor`](#flowsensor) |  |

### `FlowSensor`

The flow meter of a controller.

| Field | Type | What it is |
| --- | --- | --- |
| `id` | string | `controller:` and the id of the controller. |
| `controller_id` | string |  |
| `controller_label` | string |  |
| `controller_kind` | string |  |
| `supported` | boolean | Such a controller can have one. |
| `connected` | boolean | This one has one. |
| `gpm` | number or null | The water that flows now. |
| `age_s` | integer or null | How old the reading is. |

### `SensorGateway`

Where soil probes come from.

| Field | Type | What it is |
| --- | --- | --- |
| `source_id` | string | The id in the configuration. |
| `label` | string | The name people read. |
| `kind` | string | The kind of source, or `home_assistant`. |
| `online` | boolean | False when it has sent nothing lately. |
| `soil_count` | integer | How many soil probes it has. |

### `SoilSensor`

A soil probe.

| Field | Type | What it is |
| --- | --- | --- |
| `id` | string | Its address, for `soil_probes` of a zone. |
| `channel_label` | string | The name people read. |
| `source_id` | string | The id of its source. |
| `source_label` | string |  |
| `source_kind` | string | The kind of source. |
| `moisture_pct` | number or null | Live moisture %, if available. |
| `age_s` | integer | How old the reading is. |
| `battery_pct` | number or null | The battery. |
| `temp_f` | number or null | Soil temperature. |
| `ec` | number or null | How salty the soil is, in uS/cm. |
| `bound_zone_slug` | string or null | The zone that uses it; null when none does. |
| `bound_zone_name` | string or null | The name of that zone. |
| `excluded_from_decisions` | boolean | Its zone shows it and decides without it. |
| `stale_after_s` | integer | From this age on the reading is not used. |
| `usable_for_decisions` | boolean | The reading is good enough to decide with now. |

### `EntityManifest`

The entities the Home Assistant integration makes, and where their values are.

| Field | Type | What it is |
| --- | --- | --- |
| `schema_version` | string | The version of this form. |
| `entities` | list of [`EntityDescriptor`](#entitydescriptor) | One entry for each entity. |

### `EntityDescriptor`

One entity.

| Field | Type | What it is |
| --- | --- | --- |
| `platform` | string | The kind of entity. One of `sensor`, `binary_sensor`, `number`, `valve`, `weather`. |
| `id` | string | Its stable name. |
| `name` | string | The name people read. |
| `snapshot` | string | The snapshot that has the value. One of `tempest`, `irrigation`, `forecast`. |
| `path` | list of string | The way to the value in that snapshot, field by field. |
| `unit` | string or null | The unit of the value. |
| `device_class` | string or null | The device class of Home Assistant. |
| `state_class` | string or null | The state class of Home Assistant. |
| `icon` | string or null | An icon, where the device class has none that fits. |
| `group` | string or null | The entity belongs to this part of the device. Not always there. |
| `max` | number or null | The most. Not always there. |
| `min` | number or null | The least a `number` can be set to. Not always there. |
| `step` | number or null | The steps between. Not always there. |
| `zone_slug` | string or null | The entity belongs to this zone, and `path` starts in it. Not always there. |

### `SoilProbeRemoval`

| Field | Type | What it is |
| --- | --- | --- |
| `probe_id` | string | The `id` of the probe. |
| `also_gateway` | boolean | Forget it at the gateway too, where the gateway can do that. `false` when left out. |

### `SoilProbeRemoved`

| Field | Type | What it is |
| --- | --- | --- |
| `zones_unbound` | integer | How many zones used it. |
| `gateway` | string | `later` when the gateway will be asked, `unavailable` when it cannot be, `skipped` when that was not wanted. One of `later`, `unavailable`, `skipped`. |
| `detail` | string | What to say about the gateway; empty when there is nothing to say. |
