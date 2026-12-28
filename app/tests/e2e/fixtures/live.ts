import type { Page } from "@playwright/test";

// The one stream an open page keeps, and how a test answers it.
//
// A page asks for /api/v1/live/stream and gets three kinds of event. A test
// names the ones it wants to control; the page keeps what it was drawn with
// for the others.

export const LIVE = /\/api\/(v1\/)?live\/stream$/;

// The server draws a page with its own readings in it. A test that brings a
// yard of its own starts from an empty page, or the server's yard is there
// first, with its notices and its zones.
export const startEmpty = (page: Page) => page.context().addCookies([
  { name: "localsky_plain", value: "1", url: process.env.BASE_URL ?? "http://localhost:8091" },
]);

type Events = { weather?: unknown; irrigation?: unknown; forecast?: unknown };

export const live = (events: Events) => ({
  contentType: "text/event-stream",
  body: Object.entries(events).filter(([, data]) => data !== undefined)
    .map(([name, data]) => `event: ${name}\ndata: ${JSON.stringify(data)}\n\n`).join(""),
});

// The same from a set of recorded answers, keyed by path.
export const liveFrom = (responses: Record<string, unknown>) => live({
  weather: responses["/api/snapshot"],
  irrigation: responses["/api/irrigation/snapshot"],
  forecast: responses["/api/forecast/snapshot"],
});
