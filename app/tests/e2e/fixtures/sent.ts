import { expect } from "@playwright/test";

/** The values the server sent inside a page. They stand there as a script's
 *  strings, and a script may write a character as \u{e000}, which JSON does
 *  not know: the marks around a measurement in a sentence are such characters. */
export function sent(body: string, path = "the page") {
  const values = [...body.matchAll(/__RESOLVED_RESOURCES\["?[\w-]+"?\]\s*=\s*("(?:[^"\\]|\\.)*")/g)]
    .map(([, text]) => JSON.parse(text.replace(/\\(?:u\{([0-9a-f]+)\}|.)/g, (escape, code) =>
      code ? JSON.stringify(String.fromCodePoint(parseInt(code, 16))).slice(1, -1) : escape)))
    .find((value) => value.startsWith('{"now_epoch"'));
  expect(values, `${path} carries its values`).toBeDefined();
  return JSON.parse(values);
}
