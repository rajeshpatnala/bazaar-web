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

export const demoKillSwitch = (): S["KillSwitchDto"] => ({
  engaged: engagedFor !== null,
  latched: engagedFor !== null,
  readable: true,
  reason: engagedFor === null ? null : escapeControl(engagedFor),
  // Placeholder: the demo release checks the count in slice 43b (AC-434).
  engage_count: "demo.0",
});

export type KillAnswer =
  { status: 200; body: S["KillSwitchDto"] } | { status: 400 | 403 | 422; body: S["Problem"] };

const refuse = (
  status: 400 | 403 | 422,
  code: string,
  detail: string,
  errors: S["FieldError"][] = [],
): KillAnswer => ({
  status,
  body: { ...problemFixture(status, code), detail, errors },
});
const ok = (): KillAnswer => ({ status: 200, body: demoKillSwitch() });

const badSyntax = () => refuse(400, "bad_request", "The request could not be parsed.");
const invalid = (errors: S["FieldError"][] = []) =>
  refuse(422, "validation_error", "One or more fields are invalid.", errors);

/** The one text field of a body that holds nothing else, or the refusal. Never echoes what was sent. */
function field(raw: string, name: "reason" | "phrase"): string | KillAnswer {
  let body: unknown;
  try {
    body = JSON.parse(raw);
  } catch {
    return badSyntax();
  }
  const value =
    typeof body === "object" && body !== null && Object.keys(body).join() === name
      ? (body as Record<string, unknown>)[name]
      : undefined;
  if (typeof value !== "string") return invalid();
  // A lone half of a character pair is a syntax error to the server's parser.
  if (/\p{Cs}/u.test(value)) return badSyntax();
  if (new TextEncoder().encode(value).length > MAX_BYTES) {
    return invalid([{ field: "text", message: `Too long (${MAX_BYTES} bytes at most).` }]);
  }
  return value;
}

export function demoEngage(raw: string): KillAnswer {
  const reason = field(raw, "reason");
  if (typeof reason !== "string") return reason;
  // Engaging again writes nothing: the first reason is kept, as in `KillSwitch::engage`.
  engagedFor ??= trimmed(reason) || "unspecified";
  return ok();
}

export function demoRelease(raw: string): KillAnswer {
  const phrase = field(raw, "phrase");
  if (typeof phrase !== "string") return phrase;
  if (phrase !== RELEASE_PHRASE) {
    return refuse(
      403,
      "release_phrase_mismatch",
      "The typed release phrase does not match. The kill switch is unchanged.",
    );
  }
  engagedFor = null;
  return ok();
}
