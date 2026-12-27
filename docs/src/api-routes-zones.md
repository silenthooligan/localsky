# Zone routes

The settings of one zone. All the settings of a zone are part of the configuration.

Every address starts with `/api/v1`. [All routes](api-routes.md)

| Route | What it is for | Who may ask |
| --- | --- | --- |
| [`POST /config/zones/apply`](#post-configzonesapply) | Take over a suggestion for a zone | Signed in or at home |
| [`POST /zones/photo`](#post-zonesphoto) | Keep a picture for a zone | Signed in or at home |

## `POST /config/zones/apply`

Take over a suggestion for a zone. The server works the suggestion out again first, so an old one is not applied. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`TuningChange`](#tuningchange). A suggestion of `/irrigation/tuning`.

| Status | What it says |
| --- | --- |
| `200` | The setting was changed. [`TuningApplied`](#tuningapplied). |
| `409` | There is no such zone, or the suggestion is not the same any more. |
| `422` | The configuration would not be valid, or the request cannot be read. |
| `503` | The server runs without a database. |

## `POST /zones/photo`

Keep a picture for a zone. The file goes into the form field `file`. To show it, put the `url` of the answer into `photo_url` of the zone. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** `multipart/form-data`. The picture: JPEG, PNG, WebP or GIF, at most 10 MiB.

| Status | What it says |
| --- | --- |
| `200` | The picture is kept. [`ZonePhoto`](#zonephoto). |
| `400` | There is no field `file`, or the form is broken. |
| `413` | The picture is too large. |
| `415` | It is not one of these kinds of picture. |

## Fields

The types the routes above take and answer with.

### `TuningChange`

The suggestion to take over.

| Field | Type | What it is |
| --- | --- | --- |
| `zone_slug` | string | The slug of the zone. |
| `recommendation_id` | string | The `id` of the suggestion. |
| `field` | string | Its `field`. |
| `value` | any value | Its `suggested_value`. Can be left out. |
| `window_days` | integer or null | The `window_days` of the report it is from. Can be left out. |

### `TuningApplied`

The setting of the zone was changed.

| Field | Type | What it is |
| --- | --- | --- |
| `applied` | boolean |  |
| `zone` | string |  |
| `field` | string |  |
| `old_value` | any value |  |
| `new_value` | any value |  |
| `saved` | [`ConfigVersion`](api-routes-settings.md#configversion) or null | What was saved; null when it was there already. |
| `validation` | [`ConfigReport`](api-routes-settings.md#configreport) |  |
| `restart_required` | boolean | Some of it works only after a restart. |
| `restart_reasons` | list of string | What that is, as sentences. |
| `config` | [`Configuration`](api-routes-settings.md#configuration) or null | The configuration as it was stored, when the save named a revision. Not always there. |

### `ZonePhoto`

| Field | Type | What it is |
| --- | --- | --- |
| `url` | string | Where the picture is, for `photo_url` of the zone. |
| `filename` | string |  |
