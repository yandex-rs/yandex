# Optional image evaluation

By default, archiving does not need an AI account or contact an AI provider.
Adding `[evaluation]` to an explicitly loaded settings file opts in to sending
each new image that passes local file rules to the selected provider. You can
override it with `--no-evaluation`.

::: warning Your images leave your machine
Remote evaluation sends the original image bytes and your evaluation goal,
state, instructions, and criteria to a third party. Depending on the provider,
an upstream model operator may also receive them, and requests can cost money.
Only enable this for material you are allowed to share. Do not put secrets in
the evaluation context. Model errors are possible even for valid images; a
positive watermark or category result is not a legal or safety judgment.
:::

```text
 new original
     │
     ▼
 [files] rules ───── fail ──► nonconforming ──────► review | discard
     │ pass
     ▼
 ask the provider ── error ─► evaluation_failed ──► review | discard
     │ valid answer
     ▼
 accepted? ────────── no ───► evaluation_rejected ► review | discard
     │ yes
     ▼
 images/
```

## Providers and credentials

| `provider` | Default `model` | Credential environment variable |
| --- | --- | --- |
| `openrouter` (default) | `openai/gpt-4.1-mini` | `OPENROUTER_API_KEY` |
| `openai` | `gpt-4.1-mini` | `OPENAI_API_KEY` |

Export the selected provider's key via your shell or secret manager before
starting the program. No credential is accepted in TOML; a `.env` file is not
loaded automatically. A missing credential or invalid configuration prevents an
enabled evaluator from starting.

For another `model`, use the identifier from the selected provider's catalog
and check that it supports **image input and JSON object output in Chat
Completions**. OpenRouter is asked to route only to endpoints that support the
requested parameters. The evaluator uploads the image as a base64 data URL,
not a source URL. It accepts JPEG, PNG, WebP, and GIF data; the provider and model
can impose stricter format (for example, non-animated GIF), size, or content
limits. `evaluation.timeout_secs` defaults to 30 (range 1–300).

## Presets and goals

With a text query, the default `goal_match` preset uses that query as the goal.
With a Yandex URL, it uses the `text` parameter when present and nonblank.
Without query text, the default goal is a clear, identifiable subject.
For more specific filtering on related-image URLs, supply an explicit
`goal` as below or use a task-specific preset or question. The goal is just
text: the seed image of a related-image search is not uploaded.

```toml
# settings.toml
evaluation_rejected = "review"
evaluation_failed = "review"

[evaluation]
provider = "openrouter"
goal = "A close-up photograph of a wild insect on a flower"
preset = "goal_match"

[evaluation.state]
collection = "Field macro photography"
exclude = "Illustrations and indoor product shots"
```

Run `yandex "Macro photography nature" --config settings.toml` or pass a quoted
Yandex results URL as the first argument. `goal` overrides the input-derived
goal for either input mode. `state` is an optional map of plain text context
values. With `preset = "no_watermark"`, the evaluator asks if there is a
visible watermark, creator signature, or stock-photo overlay, and accepts
`false`; ordinary writing or logos in the photographed scene do not count.

## Custom questions

An explicit `[evaluation.question]` replaces the preset. Configure one question
with one of the following types. The model returns an object with one typed
`answer`; validity and acceptance are checked locally. The type and criteria
define what a valid answer is, and the acceptance rule determines retention.

| Type | The model answers | Kept when |
| --- | --- | --- |
| [`binary`](#binary) | `true` or `false` | The answer equals `accept` |
| [`choice`](#choice) | One of your option keys | The key is listed in `accept` |
| [`score`](#score) | A level, numbered from 1 | The level is at least `min_score` |

### Binary

```toml
[evaluation]
provider = "openai"

[evaluation.question]
type = "binary"
instructions = "Is the primary subject visibly in focus?"
criteria = { true = "The primary subject is sharp.", false = "The subject is blurred or unclear." }
accept = true
```

The answer must be a JSON boolean. `accept` defaults to `true`; set it to
`false` to keep images whose valid answer is `false`.

### Choice

```toml
[evaluation]

[evaluation.question]
type = "choice"
instructions = "Choose the main fruit category depicted in the image."
criteria = { apples = "Mostly apples.", citrus = "Mostly citrus fruits.", other = "Mixed, other, or no identifiable fruit." }
accept = ["apples", "citrus"]
```

The answer must equal an option key exactly, including case. `accept` is a
nonempty list of keys from `criteria`. A known but unaccepted key is a
rejection; an unknown key is a failure.

### Score

```toml
[evaluation]

[evaluation.question]
type = "score"
instructions = "How useful is the image as a field-identification reference?"
criteria = ["Not identifiable", "Identifiable with some features obscured", "Clear diagnostic features"]
min_score = 2
```

Score criteria are ordered lowest to highest and numbered from 1. The answer
must be an integer in that range. Scores at or above `min_score` are accepted.

## Retention and failures

| Evaluation result | Archive behavior |
| --- | --- |
| Valid, accepted answer | Keep the original under `images/`. |
| Valid, unaccepted answer | Apply top-level `evaluation_rejected`. |
| Per-image evaluation failure | Record a failure and apply top-level `evaluation_failed`. |

Both policies default to `"review"` (keep the original under `review/`). Set
either to `"discard"` to record the disposition without retaining the bytes.
Valid answers are recorded with the provider and model. Unsupported inputs,
HTTP errors, timeouts, refusals, incomplete completions, and malformed or
out-of-criteria answers are evaluation failures, never negative answers. The
evaluator does not retry failed requests or put raw provider response bodies in
archive logs. After a provider responds with HTTP 429, further evaluation
requests are skipped for that run and follow the evaluation failure policy.

## Protocol and verification

The implementation follows the public [OpenRouter Chat Completions
specification](https://openrouter.ai/docs/api/api-reference/chat/create-a-chat-completion.md)
and [OpenAI Chat Completions
specification](https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create.md).
Both document text and `image_url` content parts and JSON object output.
OpenRouter's public [models catalog](https://openrouter.ai/api/v1/models) listed
the default model with image input and `response_format` support.

The [OpenRouter Decisions SDK
reference](https://openrouter.ai/docs/client-sdks/typescript/sdks/decisions/README.md)
documents the alpha `noul` spelling and typed Decisions questions, including
image parts in `state`. A [model-specific public catalog
lookup](https://openrouter.ai/api/v1/models/perplexity/pplx-decider-v1.3:free/endpoints)
listed `perplexity/pplx-decider-v1.3:free` as text/image input with Decisions
output, and an anonymous empty POST returned HTTP 401. The referenced
multimodal compatibility guide was unavailable, and no authenticated
multimodal request was made to verify the exact model's accepted payload and
result. The alpha contract is therefore not used. The local `binary`, `choice`,
and `score` types are this tool's own configuration, not Decisions API types.

Protocol verification used public documentation and catalogs only. Unit tests
use local JSON completions and request bodies; they do not use credentials,
contact either evaluation provider, or incur charges.
