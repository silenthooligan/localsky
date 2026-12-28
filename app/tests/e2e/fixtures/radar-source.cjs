// Stands in for the sources of the animated radar while the browser suite
// runs, so a run costs the real ones nothing. pre-merge.sh starts it in a
// container that carries their host names inside the test network: the app
// under test and the browser ask the addresses they always ask, and the
// answer comes from here.
//
//   node radar-source.cjs <folder for the certificates>
//
// The sources speak HTTPS only. The certificate comes from an authority made
// at every start; the app trusts it through LOCALSKY_EXTRA_CA_CERTS
// (<folder>/ca.crt), as it would an operator's own.

const { execFileSync } = require("child_process");
const fs = require("fs");
const http2 = require("http2");
const path = require("path");

// What each name lists: itself, or the host its tiles are on.
const LISTS = { "api.librewxr.net": "api.librewxr.net", "api.rainviewer.com": "tilecache.rainviewer.com" };
const HOSTS = ["api.librewxr.net", "api.rainviewer.com", "tilecache.rainviewer.com"];
const STEP = 600; // seconds between two frames, as at both sources
// A picture without rain: 2 x 2 clear pixels.
const TILE = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAC0lEQVR42mNgQAcAABIAAeRVjecAAAAASUVORK5CYII=", "base64");

const folder = process.argv[2];
fs.mkdirSync(folder, { recursive: true });
const at = name => path.join(folder, name);
const openssl = (...args) => execFileSync("openssl", args, { stdio: ["ignore", "ignore", "inherit"] });
const key = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"];
fs.writeFileSync(at("server.ext"), `basicConstraints=CA:FALSE\nsubjectAltName=${HOSTS.map(h => `DNS:${h}`).join(",")}\n`);
openssl("req", "-x509", ...key, "-days", "2", "-subj", "/CN=LocalSky test radar CA", "-keyout", at("ca.key"), "-out", at("ca.crt"));
openssl("req", ...key, "-subj", "/CN=LocalSky test radar", "-keyout", at("server.key"), "-out", at("server.csr"));
openssl("x509", "-req", "-in", at("server.csr"), "-CA", at("ca.crt"), "-CAkey", at("ca.key"), "-CAcreateserial",
  "-days", "2", "-extfile", at("server.ext"), "-out", at("server.crt"));

// Two hours of frames up to now, and an hour of forecast from LibreWXR.
function list(name) {
  const newest = Math.floor(Date.now() / 1000 / STEP) * STEP;
  const frame = time => ({ time, path: `/v2/radar/stand-in-${time}` });
  const frames = (from, count) => Array.from({ length: count }, (_, i) => frame(newest + (from + i) * STEP));
  return {
    version: "2.0", generated: Math.floor(Date.now() / 1000), host: `https://${LISTS[name]}`,
    radar: { past: frames(-12, 13), nowcast: name === "api.librewxr.net" ? frames(1, 6) : [] },
  };
}

const server = http2.createSecureServer({ key: fs.readFileSync(at("server.key")), cert: fs.readFileSync(at("server.crt")), allowHTTP1: true },
  (request, response) => {
    const name = String(request.headers[":authority"] ?? request.headers.host).split(":")[0];
    const answer = (status, type, body, maxAge) => {
      response.writeHead(status, { "content-type": type, "cache-control": `public, max-age=${maxAge}`, "access-control-allow-origin": "*" });
      response.end(body);
    };
    if (request.url === "/public/weather-maps.json" && LISTS[name]) return answer(200, "application/json", JSON.stringify(list(name)), 60);
    if (request.url.startsWith("/v2/radar/stand-in-")) return answer(200, "image/png", TILE, 7200);
    answer(404, "text/plain", "not here", 0);
  });
server.listen(443, () => console.log("radar stand-in ready"));
