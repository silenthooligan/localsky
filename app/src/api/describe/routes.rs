//! The route table: what each address is for, who may use it, what it takes
//! and what it answers. tests/api_description.rs compares it with the router.

use super::answers;
use super::build::{schema_of, SchemaOf};
use std::collections::BTreeMap;

use schemars::JsonSchema;

pub struct Group {
    pub name: &'static str,
    pub words: &'static str,
}

const SERVER: &str = "Server and health";
const WEATHER: &str = "Weather and forecasts";
const WATERING: &str = "Watering and history";
const ZONES: &str = "Zones";
const DEVICES: &str = "Sources and devices";
const SETTINGS: &str = "Settings and notifications";
const SETUP: &str = "Setup, accounts and backup";

/// In the order of the guide.
pub const GROUPS: [Group; 7] = [
    Group {
        name: SERVER,
        words: "Which server this is, how it is doing, and what a report of a problem needs.",
    },
    Group {
        name: WEATHER,
        words: "The weather now, the forecast, what was recorded, and the layers of the map.",
    },
    Group {
        name: WATERING,
        words: "What the zones do and why, starting and stopping them, and what was done.",
    },
    Group {
        name: ZONES,
        words:
            "The settings of one zone. All the settings of a zone are part of the configuration.",
    },
    Group {
        name: DEVICES,
        words: "What is connected, and the addresses devices send their readings to.",
    },
    Group {
        name: SETTINGS,
        words: "The configuration, the location and the notifications.",
    },
    Group {
        name: SETUP,
        words: "First setup, accounts and tokens, restart and backup.",
    },
];

/// Who gets an answer. The rules are in src/auth/middleware.rs.
#[derive(Clone, Copy, PartialEq)]
pub enum Access {
    /// Everybody, also with sign-in required.
    Open,
    /// With sign-in required: a session, a token or a trusted network.
    SignIn,
    /// As `SignIn`, and with sign-in off only this machine, the home network
    /// and trusted networks.
    Trusted,
    /// A session or a token, also at home and with sign-in off.
    Account,
}

impl Access {
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::SignIn => "sign-in",
            Self::Trusted => "trusted",
            Self::Account => "account",
        }
    }

    /// What the operation says about it; the usual rule says nothing.
    pub fn words(self) -> Option<&'static str> {
        match self {
            Self::Open => Some("Answers without signing in."),
            Self::SignIn => None,
            Self::Trusted => Some(
                "Also with sign-in turned off, only this machine, the home network and \
                 trusted networks get an answer without a token.",
            ),
            Self::Account => {
                Some("Needs a session or a token, also at home and with sign-in turned off.")
            }
        }
    }
}

pub enum Content {
    Json(SchemaOf),
    /// The name of each event and the type of its data.
    Events(Vec<(&'static str, SchemaOf)>),
    /// Media types whose content is not described here.
    File(&'static [&'static str]),
    Nothing,
}

/// What a route has to do with the revision of the configuration.
#[derive(Clone, Copy, PartialEq)]
pub enum Revision {
    None,
    /// The answer names it.
    Named,
    /// The request can name the one it was made from, and an old one is refused.
    Checked,
}

pub struct Answer {
    pub status: u16,
    pub words: &'static str,
    pub content: Content,
    pub or_file: Option<&'static str>,
}

pub struct Route {
    pub group: &'static str,
    pub method: &'static str,
    pub path: &'static str,
    /// The name generated clients give the call. It stays when words change.
    pub id: &'static str,
    pub summary: &'static str,
    pub text: &'static str,
    pub access: Access,
    pub places: Vec<(&'static str, &'static str)>,
    pub query: Option<SchemaOf>,
    /// The least and the most of a number in the query.
    pub limits: Vec<(&'static str, i64, Option<i64>)>,
    pub body: Option<(&'static str, Content)>,
    pub body_required: bool,
    pub answers: Vec<Answer>,
    pub failures: Vec<(u16, &'static str)>,
    pub revision: Revision,
    pub old: bool,
}

impl Route {
    fn new(
        method: &'static str,
        path: &'static str,
        id: &'static str,
        summary: &'static str,
    ) -> Self {
        Self {
            group: "",
            method,
            path,
            id,
            summary,
            text: "",
            access: Access::SignIn,
            places: Vec::new(),
            query: None,
            limits: Vec::new(),
            body: None,
            body_required: true,
            answers: Vec::new(),
            failures: Vec::new(),
            revision: Revision::None,
            old: false,
        }
    }

    fn text(mut self, text: &'static str) -> Self {
        self.text = text;
        self
    }

    fn open(mut self) -> Self {
        self.access = Access::Open;
        self
    }

    fn trusted(mut self) -> Self {
        self.access = Access::Trusted;
        self
    }

    /// Kept for old clients.
    fn old(mut self) -> Self {
        self.old = true;
        self
    }

    fn account(mut self) -> Self {
        self.access = Access::Account;
        self
    }

    fn query<Q: JsonSchema>(mut self) -> Self {
        self.query = Some(schema_of::<Q>);
        self
    }

    /// The handler refuses a number outside these limits, or moves it inside.
    fn within(mut self, name: &'static str, least: i64, most: Option<i64>) -> Self {
        self.limits.push((name, least, most));
        self
    }

    fn answer(mut self, status: u16, words: &'static str, content: Content) -> Self {
        self.answers.push(Answer {
            status,
            words,
            content,
            or_file: None,
        });
        self
    }

    fn gives<A: JsonSchema>(self, words: &'static str) -> Self {
        self.answer(200, words, Content::Json(schema_of::<A>))
    }

    fn streams(self, words: &'static str, events: Vec<(&'static str, SchemaOf)>) -> Self {
        self.answer(200, words, Content::Events(events))
    }

    /// A part of the address in braces.
    fn place(mut self, name: &'static str, words: &'static str) -> Self {
        self.places.push((name, words));
        self
    }

    fn takes<B: JsonSchema>(mut self, words: &'static str) -> Self {
        self.body = Some((words, Content::Json(schema_of::<B>)));
        self
    }

    /// The body may be left out.
    fn may_take<B: JsonSchema>(mut self, words: &'static str) -> Self {
        self.body_required = false;
        self.takes::<B>(words)
    }

    fn takes_file(mut self, words: &'static str, kinds: &'static [&'static str]) -> Self {
        self.body = Some((words, Content::File(kinds)));
        self
    }

    /// Answers with a status and nothing else.
    fn done(self, status: u16, words: &'static str) -> Self {
        self.answer(status, words, Content::Nothing)
    }

    /// The good answer can also come as a file of this kind.
    fn or_file(mut self, kind: &'static str) -> Self {
        self.answers.last_mut().expect("an answer").or_file = Some(kind);
        self
    }

    fn fails(mut self, status: u16, words: &'static str) -> Self {
        self.failures.push((status, words));
        self
    }

    fn names_revision(mut self) -> Self {
        self.revision = Revision::Named;
        self
    }

    fn checks_revision(mut self) -> Self {
        self.revision = Revision::Checked;
        self.fails(
            409,
            "Somebody else has saved since that revision, and nothing was changed.",
        )
    }
}

fn get(path: &'static str, id: &'static str, summary: &'static str) -> Route {
    Route::new("get", path, id, summary)
}

fn post(path: &'static str, id: &'static str, summary: &'static str) -> Route {
    Route::new("post", path, id, summary)
}

fn put(path: &'static str, id: &'static str, summary: &'static str) -> Route {
    Route::new("put", path, id, summary)
}

fn delete(path: &'static str, id: &'static str, summary: &'static str) -> Route {
    Route::new("delete", path, id, summary)
}

pub fn all() -> Vec<Route> {
    let mut all = Vec::new();
    for (group, routes) in [
        (SERVER, server()),
        (WEATHER, weather()),
        (WATERING, watering()),
        (ZONES, zones()),
        (DEVICES, devices()),
        (SETTINGS, settings()),
        (SETUP, setup()),
    ] {
        all.extend(routes.into_iter().map(|mut route| {
            route.group = group;
            route
        }));
    }
    all
}

fn server() -> Vec<Route> {
    vec![
        get(
            "/info",
            "getLocalSkyInfo",
            "Which server this is and which API it speaks",
        )
        .text(
            "Read this first: `service` tells that LocalSky answered, `api_version` what its \
             answers look like, and `auth_required` whether the other addresses need a token.",
        )
        .open()
        .gives::<crate::api::info::Info>("This server."),
        get("/openapi.json", "getApiDescription", "This description")
            .text("The description of the version that is running, in the OpenAPI 3.1 format.")
            .gives::<answers::OpenApi>("The description."),
        get("/health", "getLocalSkyHealth", "How the server is doing")
            .text(
                "How long the server has run, and the state of each source and controller. A \
                 caller who has not signed in where that is required gets the status and the \
                 version, and none of the lists. A status of 200 does not say that the sources \
                 are well: read `status`, or ask with `strict=1`.",
            )
            .open()
            .query::<crate::api::health::HealthQuery>()
            .gives::<crate::api::health::HealthResponse>("The state of the server.")
            .answer(
                503,
                "Only with `strict=1`: the same answer, and its `status` is not `ok`.",
                Content::Json(schema_of::<answers::HealthRefusal>),
            ),
        get(
            "/diagnostics",
            "getDiagnostics",
            "Everything a report of a problem needs",
        )
        .text(
            "Health, version, settings, the last decision and the newest lines of the log. \
             Passwords, keys and tokens are taken out. Your location and the names you gave are \
             not, so read it before you share it. `HEAD` answers 204 when the caller may have it \
             and collects nothing.",
        )
        .trusted()
        .gives::<answers::Diagnostics>("The bundle."),
        get(
            "/diagnostics/summary",
            "getDiagnosticsSummary",
            "A short summary for a public issue",
        )
        .text(
            "Versions, counts, yes or no, and LocalSky's own names for things. Nothing you \
             typed and no location.",
        )
        .trusted()
        .gives::<crate::api::diagnostics_summary::Summary>("The summary."),
        get(
            "/updates",
            "getUpdateStatus",
            "Whether a newer version is out",
        )
        .text(
            "What the daily check found. LocalSky asks only when the check for updates is on, \
             and this address never asks by itself.",
        )
        .gives::<crate::updates::UpdateStatus>("The result of the last check."),
    ]
}

fn weather() -> Vec<Route> {
    use crate::api::{forecast, precip, weather, windgrid};
    use crate::forecast::snapshot::ForecastSnapshot;
    use crate::persistence::forecast_archive::{MAX_LEAD_H, MAX_PAGE_SIZE};
    use crate::weather::Snapshot;
    const STREAM: &str = "One event at once, then one with every change and at least every 30 \
        seconds. A comment line keeps a quiet connection open.";
    const MAP: &str = "The configured Open-Meteo model gives the values. An answer can be some \
        minutes old; the header `X-LocalSky-Fetched-Epoch` says when it was read.";
    vec![
        get("/snapshot", "getCurrentWeather", "The weather now")
            .gives::<Snapshot>("The readings."),
        get("/stream", "streamWeather", "The weather now, again with every change")
            .text(STREAM)
            .streams("Weather events.", vec![("snapshot", schema_of::<Snapshot>)]),
        get("/live/stream", "streamEverything", "Weather, watering and forecast on one connection")
            .text(
                "The three events once each, then the one that changed. This is what the app \
                 listens to: a browser allows only a few connections to one server.",
            )
            .streams(
                "Events of three kinds.",
                vec![
                    ("weather", schema_of::<Snapshot>),
                    ("irrigation", schema_of::<crate::model::IrrigationSnapshot>),
                    ("forecast", schema_of::<ForecastSnapshot>),
                ],
            ),
        get("/forecast/snapshot", "getSelectedForecast", "The forecast in use")
            .text("The first day is today in the configured time zone, also just after midnight.")
            .gives::<ForecastSnapshot>("The forecast."),
        get("/forecast/stream", "streamForecast", "The forecast in use, again with every change")
            .text(STREAM)
            .streams("Forecast events.", vec![("snapshot", schema_of::<ForecastSnapshot>)]),
        get("/forecast/window", "getForecastWindow", "Some hours of a forecast, with their sums")
            .text(
                "For a question such as whether it rains this evening. Both ends are included. A \
                 track without a forecast answers with no hours.",
            )
            .query::<forecast::WindowQuery>()
            .within("from", 0, None)
            .within("to", 0, None)
            .gives::<crate::forecast::window::ForecastWindow>("The hours and what they add up to.")
            .fails(400, "The range is reversed or longer than 48 hours.")
            .fails(404, "There is no such track."),
        get("/forecast/tracks", "listForecastTracks", "The extra forecast models")
            .text("Up to four models to compare with. They never decide about watering.")
            .gives::<Vec<crate::forecast::window::TrackStatus>>("One entry for each."),
        get("/forecast/archive", "getForecastArchive", "The forecasts as they were given")
            .text(
                "Every forecast that was read, kept for 400 days: what was expected, never what \
                 fell. With `Accept: text/csv` the answer is a table and the header \
                 `X-Next-Cursor` has the cursor.",
            )
            .query::<forecast::ArchiveParams>()
            .within("from", 0, None)
            .within("to", 0, None)
            .within("lead_h", 0, Some(i64::from(MAX_LEAD_H)))
            .within("limit", 1, Some(MAX_PAGE_SIZE as i64))
            .gives::<answers::ArchivePage>("One page.")
            .or_file("text/csv")
            .fails(400, "A parameter is out of its range.")
            .fails(503, "The server runs without a database."),
        get("/forecast/bias", "getForecastBias", "How right the forecast rain has been")
            .gives::<forecast::BiasResponse>("A factor for each month.")
            .fails(503, "The server runs without a database."),
        get("/weather/history", "getWeatherHistory", "The recorded weather of the last hours")
            .query::<weather::HistoryQuery>()
            .gives::<crate::history::types::WeatherHistory>("One list for each reading."),
        get("/weather/readings", "getSourceReadings", "What one source last sent")
            .text("To see whether a new sensor arrives and under which name. An unknown id answers with an empty list.")
            .query::<weather::ReadingsQuery>()
            .gives::<Vec<weather::SourceReading>>("The newest value of each reading, newest first."),
        get("/sources/openmeteo/models", "listForecastModels", "The forecast models to choose from")
            .gives::<Vec<crate::forecast::model_catalog::ForecastModel>>("The models at Open-Meteo that LocalSky knows."),
        get("/radar/windgrid", "getWindGrid", "The wind over a map")
            .text(MAP)
            .query::<windgrid::WindGridQuery>()
            .gives::<Vec<windgrid::WindRecord>>("Two records, for the wind from the west and from the south, in m/s.")
            .fails(400, "`bbox` is not four numbers in order.")
            .fails(502, "Open-Meteo did not answer."),
        get("/radar/precip", "getRainGrid", "The rain of the next two hours over a map")
            .text(MAP)
            .query::<precip::PrecipQuery>()
            .gives::<precip::PrecipResponse>("A frame for every 15 minutes.")
            .fails(400, "`bbox` is not four numbers in order.")
            .fails(502, "Open-Meteo did not answer."),
        get("/radar/tropical", "getStorms", "The tropical storms of the world")
            .text(
                "From the hurricane centers of the United States and Japan and the Joint Typhoon \
                 Warning Center. An agency that does not answer is marked in `sources`.",
            )
            .gives::<answers::Storms>("The storms."),
        get("/radar/frames/{provider}", "listRadarFrames", "The radar pictures of a source")
            .trusted()
            .place("provider", "The name of a radar source, such as `rainviewer`.")
            .gives::<answers::RadarFrames>("The pictures there are.")
            .fails(404, "There is no such source here, or this server keeps no pictures.")
            .fails(502, "The source did not answer."),
        get("/radar/tiles/{provider}/{tile}", "getRadarTile", "One tile of a radar picture")
            .text("A tile this server has not kept yet is fetched from the source first.")
            .trusted()
            .place("provider", "The name of a radar source.")
            .place("tile", "The `path` of a frame, then `/{size}/{z}/{x}/{y}/2/1_1.png` with a size of 256 or 512. It keeps its slashes.")
            .answer(200, "The picture.", Content::File(&["image/png", "image/webp"]))
            .fails(404, "There is no such tile, or this server keeps no pictures.")
            .fails(429, "The source allows no more requests for now.")
            .fails(502, "The source did not answer."),
        get("/radar/tiles", "getRadarStore", "Whether this server keeps radar pictures")
            .trusted()
            .gives::<answers::RadarStore>("The setting and the space used."),
    ]
}

fn watering() -> Vec<Route> {
    use crate::api::irrigation;
    use crate::history::types;
    use crate::model::{self, IrrigationSnapshot};
    const NO_DATABASE: &str = "The server runs without a database.";
    vec![
        get("/irrigation/snapshot", "getIrrigationState", "The zones and the decision for the next run")
            .text("The weather this rests on is in it too, as the watering saw it.")
            .gives::<IrrigationSnapshot>("The state of the watering."),
        get("/irrigation/stream", "streamIrrigation", "The state of the watering, again with every change")
            .text("One event at once, then one with every change. A comment line keeps a quiet connection open.")
            .streams("Watering events.", vec![("snapshot", schema_of::<IrrigationSnapshot>)]),
        post("/irrigation/action", "waterOrPause", "Run and stop zones, pause, decide by hand")
            .text(
                "Sends the command to the controller and answers when the controller took it. \
                 Whether the valve did it is in the state after `confirm_within_s`. A refusal \
                 has a `code` to test for and often a `hint` for a person.",
            )
            .trusted()
            .takes::<irrigation::Action>("What to do.")
            .gives::<answers::WateringDone>("It was done.")
            .fails(400, "There is no such zone, limit, switch or mode, or the value is out of its range.")
            .fails(422, "The zone has had its watering time for today, or the request cannot be read.")
            .fails(424, "The controller refused LocalSky's sign-in. This is not about your token.")
            .fails(429, "The controller's service allows no more requests for now.")
            .fails(501, "This controller cannot do that.")
            .fails(502, "The controller did not answer or refused.")
            .fails(503, "There is no controller, watering is on hold, or the server runs without a database."),
        get("/irrigation/quick-run", "getQuickRun", "The Quick Run now, or whether one can start")
            .gives::<model::quick_run::QuickRunView>("The zones to choose from and the last run.")
            .fails(503, "The history cannot be read."),
        post("/irrigation/quick-run", "startQuickRun", "Run some zones one after another")
            .trusted()
            .takes::<model::quick_run::QuickRunRequest>("The zones, at most 6 hours together.")
            .gives::<model::quick_run::QuickRunStatus>("The run that started, or the one with this `request_id`.")
            .fails(409, "Something waters already, the controller does not answer, or the `request_id` belongs to another run.")
            .fails(422, "A zone or its time cannot be used, or the request cannot be read.")
            .fails(503, "There is no controller, or the history cannot be saved."),
        post("/irrigation/quick-run/stop", "stopQuickRun", "Stop the Quick Run")
            .trusted()
            .takes::<crate::api::quick_run::StopRequest>("Which one.")
            .gives::<model::quick_run::QuickRunStatus>("The run, stopping.")
            .fails(422, "The request cannot be read.")
            .fails(409, "No Quick Run is active.")
            .fails(503, "There is no controller, or the history cannot be saved."),
        post("/irrigation/notification-stop", "stopFromNotification", "Stop the run a notification is about")
            .text("Stops only that run, so that an old notification cannot stop a later one.")
            .trusted()
            .takes::<answers::NotifiedRun>("The run.")
            .gives::<answers::NotificationStopped>("The stop was sent.")
            .fails(409, "The run is over.")
            .fails(422, "The request cannot be read.")
            .fails(502, "The controller did not confirm the stop.")
            .fails(503, "There is no controller."),
        post("/irrigation/simulate", "simulateDecision", "What the decision would be with other weather")
            .text("Asks the same rules with your numbers. Nothing is saved and nothing waters.")
            .takes::<model::SimRequest>("The numbers to change.")
            .gives::<model::SimResult>("Both decisions.")
            .fails(422, "The request cannot be read."),
        get("/irrigation/history", "getWateringHistory", "What ran and what was decided")
            .text("With `days=0` the answer has everything that is kept.")
            .query::<irrigation::HistoryQuery>()
            .within("days", 0, Some(i64::from(irrigation::HISTORY_MAX_DAYS)))
            .gives::<types::HistoryWindow>("The runs and the mornings."),
        get("/irrigation/decisions", "getWateringDecisions", "Each change of the decision, and why")
            .query::<irrigation::HistoryQuery>()
            .within("days", 1, Some(i64::from(irrigation::DECISIONS_MAX_DAYS)))
            .gives::<types::DecisionWindow>("The changes."),
        get("/irrigation/accuracy", "getDecisionAccuracy", "How often the decision was right about rain")
            .query::<irrigation::HistoryQuery>()
            .within("days", 1, Some(i64::from(irrigation::DECISIONS_MAX_DAYS)))
            .gives::<model::AccuracyResult>("One row for each day, and the count."),
        get("/irrigation/export", "exportHistory", "The history as a file")
            .text("A table of the runs, or with `format=json` runs and decisions.")
            .query::<irrigation::ExportQuery>()
            .within("days", 1, Some(i64::from(types::EXPORT_MAX_DAYS)))
            .gives::<answers::HistoryExport>("The file.")
            .or_file("text/csv"),
        get("/irrigation/tuning", "getTuningReport", "Settings that could suit a zone better")
            .query::<irrigation::TuningQuery>()
            .gives::<types::TuningReport>("At most one suggestion for each zone.")
            .fails(503, NO_DATABASE),
        post("/irrigation/tuning/dismiss", "dismissTuning", "Hide a suggestion")
            .trusted()
            .takes::<irrigation::TuningDismissBody>("Which one, and for how long.")
            .gives::<answers::TuningDismissed>("It is hidden.")
            .fails(422, "Something is missing, or there is no such `kind`."),
        post("/irrigation/tuning/undismiss", "undismissTuning", "Show the suggestions for a setting again")
            .trusted()
            .takes::<irrigation::TuningUndismissBody>("The zone and the setting.")
            .gives::<answers::TuningReminded>("They can come again.")
            .fails(422, "Something is missing."),
        get("/irrigation/soil-invite", "getSoilInvite", "Whether to offer watering by soil moisture")
            .text("For the app's own message about it.")
            .gives::<answers::SoilInvite>("The offer."),
        post("/irrigation/soil-invite/dismiss", "dismissSoilInvite", "Hide the offer to water by soil moisture")
            .trusted()
            .takes::<irrigation::SoilInviteDismissBody>("For how long.")
            .gives::<answers::SoilInviteState>("Where the offer stands now.")
            .fails(422, "There is no such `kind`."),
        get("/irrigation/explanation", "explainDecision", "The decision, explained by AI")
            .text("Needs AI explanations, which are off unless you set them up.")
            .gives::<irrigation::AdvisorEnvelope<String>>("The text, or why there is none."),
        get("/irrigation/anomalies", "findAnomalies", "What AI finds unusual")
            .text("Needs AI explanations, which are off unless you set them up.")
            .gives::<irrigation::AdvisorEnvelope<Vec<crate::llm::advisor::Anomaly>>>("The list, or why there is none."),
        get("/irrigation/shadow/snapshot", "getShadowSnapshot", "Shadow mode, which is gone")
            .old()
            .gives::<answers::Shadow>("Always the same."),
        get("/irrigation/shadow/diff", "getShadowDiff", "Shadow mode, which is gone")
            .old()
            .gives::<answers::Shadow>("Always the same."),
    ]
}

fn zones() -> Vec<Route> {
    use crate::api::{config, photos};
    vec![
        post("/zones/photo", "uploadZonePhoto", "Keep a picture for a zone")
            .text("The file goes into the form field `file`. To show it, put the `url` of the answer into `photo_url` of the zone.")
            .trusted()
            .takes_file("The picture: JPEG, PNG, WebP or GIF, at most 10 MiB.", &["multipart/form-data"])
            .gives::<photos::UploadResponse>("The picture is kept.")
            .fails(400, "There is no field `file`, or the form is broken.")
            .fails(413, "The picture is too large.")
            .fails(415, "It is not one of these kinds of picture."),
        post("/config/zones/apply", "applyTuning", "Take over a suggestion for a zone")
            .text("The server works the suggestion out again first, so an old one is not applied.")
            .trusted()
            .takes::<config::ZoneApplyBody>("A suggestion of `/irrigation/tuning`.")
            .gives::<answers::TuningApplied>("The setting was changed.")
            .fails(409, "There is no such zone, or the suggestion is not the same any more.")
            .fails(422, "The configuration would not be valid, or the request cannot be read.")
            .fails(503, "The server runs without a database."),
    ]
}

fn devices() -> Vec<Route> {
    use crate::api::{ingest, manifest, sensors};
    use crate::discovery::ecowitt::DiscoveredGateway;
    const FORM: &[&str] = &["application/x-www-form-urlencoded"];
    vec![
        get("/devices", "listDevices", "Everything that is connected")
            .gives::<Vec<crate::devices::Device>>("The devices, each with its sensors or zones."),
        get("/devices/discover", "discoverGateways", "Look for gateways on the home network")
            .text("Takes some seconds. Only a caller who is signed in or at home makes LocalSky search.")
            .gives::<Vec<DiscoveredGateway>>("The gateways that answered."),
        get("/sensors/inventory", "getSensorInventory", "The soil probes and flow meters")
            .gives::<sensors::InventoryResponse>("The probes and meters, with the zones that use them."),
        get("/sensors/soil", "listSoilSensors", "The soil probes to choose from")
            .gives::<Vec<sensors::DiscoveredSensor>>("The probes."),
        get("/sensors/discovered", "listDiscoveredSensors", "Every sensor that has sent something")
            .gives::<BTreeMap<String, Vec<sensors::DiscoveredSensor>>>("The sensors, by what they measure."),
        post("/sensors/soil/remove", "removeSoilProbe", "Remove a soil probe")
            .text("The zones forget it at once. Its recorded readings go two minutes later; until then `/config/put_back` undoes it.")
            .trusted()
            .takes::<sensors::RemoveSoilReq>("The probe.")
            .gives::<sensors::RemoveSoilResp>("It is removed.")
            .fails(422, "The request cannot be read.")
            .fails(503, "The configuration cannot be changed here."),
        get("/sensors/manifest", "getEntityManifest", "The entities for Home Assistant")
            .text("What the Home Assistant integration builds its entities from.")
            .gives::<manifest::Manifest>("The entities."),
        post("/ingest/ecowitt", "receiveEcowitt", "Readings from an Ecowitt gateway")
            .text("Set this as the custom server of the gateway, in the Ecowitt form. The same is at `/ingest/ecowitt` without `/api/v1`. A gateway with a wrong shared secret gets the same answer, and nothing is recorded. When no reading appears, `/weather/readings` with the id of the source says what was recorded last and how old it is.")
            .open()
            .takes_file("The form the gateway sends.", FORM)
            .done(200, "The form was received.")
            .fails(503, "No source of the kind `ecowitt_local` is configured."),
        post("/ingest/webhook/{id}", "receiveWebhook", "Readings from a device of your own")
            .text("A source of the kind `http_webhook` says what is read from the JSON. The same is at `/ingest/webhook/{id}` without `/api/v1`.")
            .open()
            .place("id", "The id of the source.")
            .query::<ingest::WebhookQuery>()
            .takes_file("Any JSON.", &["application/json"])
            .done(200, "The readings were taken.")
            .fails(404, "There is no such source.")
            .fails(422, "Nothing could be read from it, or the token is wrong."),
    ]
}

fn settings() -> Vec<Route> {
    use crate::api::{config, location, notifications};
    use crate::push::api as push;
    const RESTART: &str = "Most of it works at once; the answer says what needs a restart.";
    const NO_STORE: &str = "The server runs without a database.";
    const UNREADABLE: &str = "The request cannot be read.";
    vec![
        get("/config", "getConfig", "The configuration")
            .text("Passwords and keys are replaced by a mark. Send the mark back and the saved value stays.")
            .gives::<answers::Configuration>("The configuration, or its first values before setup.")
            .names_revision(),
        put("/config", "saveConfig", "Save the whole configuration")
            .text(RESTART)
            .trusted()
            .query::<config::ConfigSaveParams>()
            .takes::<answers::Configuration>("The configuration, whole. What is left out goes back to its first value.")
            .gives::<answers::ConfigSaved>("It is saved.")
            .checks_revision()
            .fails(400, "The mark of a secret stands where there is no saved secret.")
            .fails(422, "The configuration is not valid; `detail` says why."),
        get("/config/validate", "validateConfig", "What is wrong with the saved configuration")
            .gives::<answers::ConfigCheck>("Errors and warnings."),
        post("/config/preview", "previewConfig", "Check a configuration without saving it")
            .trusted()
            .takes::<config::PreviewBody>("The configuration to check.")
            .gives::<config::PreviewResult>("Whether it could be saved.")
            .fails(422, UNREADABLE),
        get("/config/schema", "getConfigSchema", "The fields of the configuration")
            .gives::<answers::ConfigSchema>("A JSON Schema."),
        get("/config/snapshots", "listConfigSnapshots", "The configurations from before")
            .gives::<answers::KeptConfigs>("The kept ones.")
            .names_revision(),
        post("/config/rollback", "rollBackConfig", "Go back to a configuration from before")
            .text(RESTART)
            .trusted()
            .query::<config::RollbackQuery>()
            .may_take::<config::RollbackBody>("Which one.")
            .gives::<answers::RolledBack>("It is in use again.")
            .checks_revision()
            .fails(400, "Neither the body nor the query says which one.")
            .fails(404, "There is no such configuration.")
            .fails(422, "The kept configuration is not valid any more, or the request cannot be read."),
        post("/config/put_back", "putBack", "Put back a source, zone or soil probe that was removed")
            .text(RESTART)
            .trusted()
            .takes::<config::PutBackBody>("What to put back.")
            .gives::<answers::ConfigSaved>("It is back.")
            .names_revision()
            .fails(404, "No kept configuration has it.")
            .fails(422, "The configuration would not be valid with it, or the request cannot be read."),
        get("/config/raw", "getConfigText", "The configuration as text")
            .trusted()
            .query::<config::RawQuery>()
            .answer(200, "The file in TOML, empty before setup.", Content::File(&["text/plain"]))
            .names_revision(),
        put("/config/raw", "saveConfigText", "Save the configuration as text")
            .text(RESTART)
            .trusted()
            .query::<config::ConfigSaveParams>()
            .takes_file("The file in TOML, whole.", &["text/plain"])
            .gives::<answers::ConfigTextSaved>("It is saved.")
            .checks_revision()
            .fails(400, "The mark of a secret stands where there is no saved secret.")
            .fails(422, "The text cannot be read or is not valid; `detail` says why."),
        get("/config/field_sources", "getFieldSources", "Which source gives which reading")
            .gives::<config::FieldSourcesResponse>("The choices and what is chosen."),
        get("/config/source_catalog", "getWeatherServices", "The weather services to choose from")
            .query::<config::CatalogPlace>()
            .gives::<config::SourceCatalogResponse>("The services, with what suits the place."),
        get("/location", "getMapCenter", "Where the map starts")
            .gives::<crate::radar_catalog::center::MapCenter>("The place."),
        get("/location/timezone", "getTimezone", "The time zone of a place")
            .query::<location::LatLonQuery>()
            .gives::<answers::TimezoneAt>("The time zone."),
        get("/location/elevation", "getElevation", "How high a place is")
            .text("Asks Open-Meteo.")
            .query::<location::LatLonQuery>()
            .gives::<answers::ElevationAt>("The height.")
            .fails(502, "Open-Meteo did not answer."),
        post("/notifications/test", "testNotification", "Send a message by ntfy or Slack")
            .text("To try settings before they are saved.")
            .trusted()
            .takes::<notifications::TestBody>("The service and its settings.")
            .gives::<answers::NotificationTested>("The service took the message.")
            .fails(400, "The settings are not complete.")
            .fails(422, UNREADABLE)
            .fails(429, "Another test is under way.")
            .fails(502, "The service did not take it; `detail` says why."),
        get("/push/status", "getPushStatus", "Whether browsers can get notifications")
            .gives::<answers::PushReady>("The state."),
        get("/push/vapid-key", "getPushKey", "The key a browser needs to subscribe")
            .gives::<answers::PushKey>("The public key.")
            .fails(503, "The server has no key."),
        post("/push/subscribe", "subscribePush", "Send notifications to a browser")
            .trusted()
            .takes::<push::SubscribeBody>("The browser.")
            .gives::<answers::Done>("It gets them now.")
            .fails(422, UNREADABLE)
            .fails(503, NO_STORE),
        post("/push/unsubscribe", "unsubscribePush", "Send no more notifications to a browser")
            .trusted()
            .takes::<push::UnsubscribeBody>("The browser.")
            .gives::<answers::PushRemoved>("It gets no more.")
            .fails(422, UNREADABLE)
            .fails(503, NO_STORE),
        post("/push/preferences/read", "readPushPreferences", "What a browser wants to hear of")
            .text("A POST, because the address of the browser is a secret and belongs in the body.")
            .trusted()
            .takes::<push::SubscribeBody>("The browser.")
            .gives::<answers::PushChoices>("Its choices.")
            .fails(404, "The browser is not subscribed.")
            .fails(422, UNREADABLE)
            .fails(503, NO_STORE),
        post("/push/preferences", "savePushPreferences", "Change what a browser wants to hear of")
            .trusted()
            .takes::<push::PreferencesBody>("The browser and its choices.")
            .gives::<answers::PushChoices>("The choices now.")
            .fails(404, "The browser is not subscribed.")
            .fails(422, "The times are not valid, or the request cannot be read.")
            .fails(503, NO_STORE),
        post("/push/test", "testPush", "Send a notification to one browser")
            .trusted()
            .takes::<push::SubscribeBody>("The browser.")
            .gives::<answers::Done>("The push service took it.")
            .fails(404, "The browser is not subscribed.")
            .fails(422, UNREADABLE)
            .fails(429, "The last test was a moment ago.")
            .fails(502, "The push service did not take it; `detail` says why.")
            .fails(503, "The server has no key or no database."),
    ]
}

fn setup() -> Vec<Route> {
    use crate::api::{auth, system, wizard};
    const UNREADABLE: &str = "The request cannot be read.";
    const TRY: &str = "Saves nothing.";
    const GZIP: &[&str] = &["application/gzip"];
    vec![
        get("/wizard/state", "getSetupState", "Whether setup is finished or started")
            .gives::<answers::SetupState>("The state."),
        get("/wizard/draft", "getSetupDraft", "What setup has so far")
            .gives::<crate::config_files::wizard::WizardDraft>("The draft, or an empty one."),
        put("/wizard/draft", "saveSetupDraft", "Save what setup has so far")
            .trusted()
            .takes::<crate::config_files::wizard::WizardDraft>("The draft, whole.")
            .done(204, "It is saved.")
            .fails(400, "The mark of a secret stands where there is no saved secret.")
            .fails(409, "Somebody else changed the draft; read it again.")
            .fails(422, UNREADABLE),
        delete("/wizard/draft", "deleteSetupDraft", "Start setup again")
            .trusted()
            .done(204, "The draft is gone."),
        post("/wizard/seed_current", "startSetupFromConfig", "Start setup with the saved configuration")
            .trusted()
            .gives::<answers::Done>("The draft has it now.")
            .fails(409, "There is no configuration."),
        post("/wizard/apply", "applySetup", "Finish setup")
            .text("The draft becomes the configuration.")
            .trusted()
            .gives::<answers::SetupApplied>("The configuration is saved.")
            .checks_revision()
            .fails(404, "There is no draft.")
            .fails(422, "The draft is not a valid configuration; `detail` says why."),
        post("/wizard/test_source", "testSource", "Check the settings of a source")
            .old()
            .text("Says whether the settings can be read, and asks nobody. Saves nothing. The answer is JSON with `ok`, `id` and `note`, sent as `text/plain`.")
            .takes::<wizard::TestSourceBody>("The source.")
            .answer(200, "The settings can be read. Whether readings come shows after setup.", Content::File(&["text/plain"]))
            .fails(422, UNREADABLE),
        post("/wizard/test_controller", "testController", "Ask a sprinkler controller whether it answers")
            .text(TRY)
            .takes::<wizard::TestControllerBody>("The controller.")
            .gives::<answers::ControllerTested>("It answered.")
            .fails(422, "This kind of controller cannot be asked, or the request cannot be read.")
            .fails(502, "It did not answer.")
            .fails(400, "The mark of a secret stands where there is no saved secret, or the address is not the one it was saved with.")
            .fails(403, "The request does not come from the home network, and nobody is signed in."),
        post("/wizard/scan_zones", "listControllerZones", "The zones a sprinkler controller has")
            .text(TRY)
            .takes::<wizard::TestControllerBody>("The controller.")
            .gives::<answers::FoundStations>("The zones.")
            .fails(422, "This kind of controller cannot be asked, or the request cannot be read.")
            .fails(502, "It did not answer.")
            .fails(400, "The mark of a secret stands where there is no saved secret, or the address is not the one it was saved with.")
            .fails(403, "The request does not come from the home network, and nobody is signed in."),
        post("/wizard/probe_soil", "findSoilProbes", "The soil probes of an Ecowitt gateway")
            .text(TRY)
            .takes::<wizard::ProbeSoilBody>("The gateway.")
            .gives::<answers::FoundSoilProbes>("The probes.")
            .fails(422, "The address is missing or not one at home.")
            .fails(502, "The gateway did not answer.")
            .fails(403, "The request does not come from the home network, and nobody is signed in."),
        post("/wizard/test_llm", "testAiService", "Ask the AI service whether it answers")
            .text(TRY)
            .takes::<wizard::TestLlmBody>("The AI service.")
            .gives::<answers::AiServiceTested>("What it answered.")
            .fails(422, UNREADABLE)
            .fails(502, "It cannot be used.")
            .fails(400, "The mark of a secret stands where there is no saved secret, or the address is not the one it was saved with.")
            .fails(403, "The request does not come from the home network, and nobody is signed in."),
        get("/wizard/discover", "discoverDevices", "Look for devices on the home network")
            .text("Takes some seconds.")
            .gives::<answers::FoundDevices>("What was found.")
            .fails(403, "The request does not come from the home network, and nobody is signed in."),
        get("/wizard/geocode", "findPlace", "Look up an address")
            .text("Asks the address service of the US Census and OpenStreetMap.")
            .query::<wizard::GeocodeQuery>()
            .gives::<Vec<wizard::GeocodeResult>>("The places that fit; empty when none does.")
            .fails(429, "Too many searches; wait a minute.")
            .fails(403, "The request does not come from the home network, and nobody is signed in.")
            .fails(502, "The address service did not answer."),
        get("/auth/status", "getSignInStatus", "Whether sign-in is required")
            .open()
            .gives::<answers::SignInStatus>("The state."),
        post("/auth/setup", "createAccount", "Make the first account")
            .text("Also turns sign-in on. There can be one account.")
            .open()
            .takes::<auth::Credentials>("The name and password.")
            .answer(201, "The account is there. Sign in with it next.", Content::Json(schema_of::<answers::AccountMade>))
            .fails(400, UNREADABLE)
            .fails(409, "There is an account already.")
            .fails(422, "The name or password cannot be used.")
            .fails(429, "Too many attempts; wait a minute."),
        post("/auth/login", "signIn", "Sign in")
            .text("The answer sets the session cookie. A program uses a token and needs no session.")
            .open()
            .takes::<auth::Credentials>("The name and password.")
            .gives::<answers::Done>("You are signed in.")
            .fails(401, "The name or password is wrong.")
            .fails(400, UNREADABLE)
            .fails(429, "Too many attempts; wait a minute."),
        post("/auth/logout", "signOut", "Sign out")
            .gives::<answers::Done>("The session is over."),
        get("/auth/session", "getSession", "Who is signed in")
            .gives::<answers::Session>("The user, or why none is needed."),
        get("/auth/tokens", "listTokens", "The API tokens")
            .gives::<answers::Tokens>("Their names and when they were used."),
        post("/auth/tokens", "createToken", "Make an API token")
            .account()
            .takes::<auth::NewToken>("Its name.")
            .answer(201, "The token, shown this once.", Content::Json(schema_of::<answers::TokenMade>))
            .fails(400, UNREADABLE)
            .fails(422, "The name cannot be used."),
        delete("/auth/tokens/{id}", "deleteToken", "Delete an API token")
            .account()
            .place("id", "The `id` of the token.")
            .done(204, "It does not work any more.")
            .fails(404, "There is no such token."),
        post("/system/restart", "restart", "Restart LocalSky")
            .text("Takes about a second. `started_ms` of `/info` changes when it is over.")
            .trusted()
            .may_take::<system::RestartReq>("Whether to wait for the watering.")
            .answer(202, "It restarts now.", Content::Json(schema_of::<system::RestartResp>))
            .fails(409, "A zone runs; `zones` says which.")
            .fails(422, UNREADABLE),
        get("/backup", "downloadBackup", "Download a backup")
            .text("The configuration with its passwords and keys, and the database. Keep it safe.")
            .trusted()
            .answer(200, "The backup.", Content::File(GZIP)),
        get("/backup/status", "backupStatus", "The backups LocalSky makes by itself")
            .trusted()
            .gives::<crate::model::backup::BackupStatus>("When, how many, the last one, and why there is none."),
        get("/backup/last", "downloadLastBackup", "Download the last of those backups")
            .text("The file as it is in its folder. It holds the passwords and keys too.")
            .trusted()
            .answer(200, "The backup.", Content::File(GZIP))
            .fails(404, "There is none yet.")
            .fails(503, "The folder cannot be read; `error` says why."),
        get("/backup/snapshots", "listBackupSnapshots", "The configurations from before")
            .text("The same as `/config/snapshots`.")
            .trusted()
            .gives::<answers::KeptConfigs>("The kept ones."),
        post("/backup/restore", "restoreBackup", "Restore a backup")
            .text("Everything in the file is checked first. A database comes into use with the next start.")
            .trusted()
            .takes_file("A form with the backup in the field `bundle`. In its place `config` takes a settings file and `db` a database.", &["multipart/form-data"])
            .gives::<answers::Restored>("It is accepted.")
            .checks_revision()
            .fails(400, "The file is missing or is not a backup.")
            .fails(422, "Something in it cannot be used; `error` says what."),
    ]
}
