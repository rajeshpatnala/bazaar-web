/** The demo alarm and kill switch. State lives in this module only, so a reload resets it. */
import type { components } from "../../api/schema";
import { problemFixture } from "../../mocks/handlers";
import { istAt } from "./time";

type S = components["schemas"];

const startedAt = Date.now();
export const demoAlarms = (): S["AlarmDto"][] => [
  {
    code: "demo_alarm",
    message: "Demo alarm: an invented example of a warning. It is not about any real account.",
    since: istAt(-600_000, startedAt),
  },
];

/** The phrase the release screen asks for: `kill_switch_release_phrase` as shipped in config/risk.toml. */
const RELEASE_PHRASE = "RELEASE KILL SWITCH";
const MAX_BYTES = 500;

// Control characters, then Unicode format characters and the line and paragraph separators.
const UNSAFE =
  /[\p{Cc}\u{ad}\u{600}-\u{605}\u{61c}\u{6dd}\u{70f}\u{180e}\u{200b}-\u{200f}\u{2028}-\u{202e}\u{2060}-\u{206f}\u{feff}\u{fff9}-\u{fffb}\u{1d173}-\u{1d17a}\u{e0001}\u{e0020}-\u{e007f}]/gu;

/** The rule of `escape_control` in crates/server/src/dto/mod.rs. */
export const escapeControl = (s: string): string =>
  s.replace(UNSAFE, (c) => {
    const n = c.codePointAt(0)!;
    return n <= 0xff ? `\\x${n.toString(16).padStart(2, "0")}` : `\\u{${n.toString(16)}}`;
  });

/** Rust's `str::trim` (Unicode White_Space), which differs from JavaScript's `trim`. */
const trimmed = (s: string) => s.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "");

/** The stored reason, unescaped. `null` means released. */
let engagedFor: string | null = null;
// `engage_count` as the server builds it: an id for this load of the page, then the engages since. The id is the load
// time, so a value read before a reload never matches, and like every other demo time it is the only part that moves
// with the clock (AC-458).
const loadId = new Date(startedAt).toISOString();
let engages = 0;
const engageCount = () => `${loadId}.${engages}`;

export const demoKillSwitch = (): S["KillSwitchDto"] => ({
  engaged: engagedFor !== null,
  latched: engagedFor !== null,
  readable: true,
  reason: engagedFor === null ? null : escapeControl(engagedFor),
  engage_count: engageCount(),
});

type Refused = 400 | 403 | 409 | 422;
export type KillAnswer = { status: 200; body: S["KillSwitchDto"] } | { status: Refused; body: S["Problem"] };

const refuse = (status: Refused, code: string, detail: string, errors: S["FieldError"][] = []): KillAnswer => ({
  status,
  body: { ...problemFixture(status, code), detail, errors },
});
const ok = (): KillAnswer => ({ status: 200, body: demoKillSwitch() });

const badSyntax = () => refuse(400, "bad_request", "The request could not be parsed.");
const invalid = (errors: S["FieldError"][] = []) =>
  refuse(422, "validation_error", "One or more fields are invalid.", errors);

/**
 * The text fields of a body that holds exactly those keys (any order), or the refusal. Never echoes what was sent.
 * `named`: a missing or non-string field is a 422 naming it, as the release route does; otherwise no field is named.
 */
function fields<K extends string>(raw: string, names: readonly K[], named: boolean): Record<K, string> | KillAnswer {
  let body: unknown;
  try {
    body = JSON.parse(raw);
  } catch {
    return badSyntax();
  }
  if (typeof body !== "object" || body === null || Array.isArray(body)) return invalid();
  const keys = Object.keys(body);
  if (keys.some((k) => !(names as readonly string[]).includes(k))) return invalid();
  const out: Partial<Record<K, string>> = {};
  for (const name of names) {
    const value = (body as Record<string, unknown>)[name];
    if (typeof value !== "string") return invalid(named ? [{ field: name, message: "Required, as a string." }] : []);
    out[name] = value;
  }
  const values: string[] = Object.values(out);
  // A lone half of a character pair is a syntax error to the server's parser.
  if (values.some((v) => /\p{Cs}/u.test(v))) return badSyntax();
  if (values.some((v) => new TextEncoder().encode(v).length > MAX_BYTES)) {
    return invalid([{ field: "text", message: `Too long (${MAX_BYTES} bytes at most).` }]);
  }
  return out as Record<K, string>;
}

const refused = (a: Record<string, string> | KillAnswer): a is KillAnswer => typeof a.status === "number";

export function demoEngage(raw: string): KillAnswer {
  const body = fields(raw, ["reason"], false);
  if (refused(body)) return body;
  // Engaging again writes nothing: the first reason is kept, as in `KillSwitch::engage`. The count still moves.
  engagedFor ??= trimmed(body.reason) || "unspecified";
  engages += 1;
  return ok();
}

/** The checks of the release route, in its order: body (422), phrase (403), then the count read by the dialog (409). */
export function demoRelease(raw: string): KillAnswer {
  const body = fields(raw, ["phrase", "engage_count"], true);
  if (refused(body)) return body;
  if (body.phrase !== RELEASE_PHRASE) {
    return refuse(403, "release_phrase_mismatch", "The typed release phrase does not match. The kill switch is unchanged.");
  }
  if (body.engage_count !== engageCount()) {
    return refuse(
      409,
      "kill_switch_changed",
      "The kill switch was engaged again since this dialog opened. Nothing was released; it stays engaged.",
    );
  }
  engagedFor = null;
  return ok();
}
