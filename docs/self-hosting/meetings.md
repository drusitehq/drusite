# Meeting transcription

People press **Start transcribing** on a meeting's page in the apps (or upload a recording), and
its transcript goes into the page; when they press **Summarize**, a summary with decisions and
action items is written from the transcript and their notes. Each recording is an attachment of
the page. With a model from the server's or the person's account providers, transcribing and
summarizing each run as a **job on the server** (`POST …/meetings/{page}/transcribe`, then
`…/summarize`), so the app can be closed or the phone locked. With a model kept on the device, they
run on the device, which must stay open. Apps before 0.7.4 ask for both at once, and still get
both. How it looks to people is in [Meeting notes](../using/meetings.md).

## What it needs

- A **transcription model**: kind `openai-compatible`, `openai`, `mistral` or `google`. Anthropic
  and OpenRouter take no audio.
- A **chat model** for the summary: any kind.
- Both as [AI providers](ai.md), with defaults if you like:

```toml
[ai.providers.speech]
name = "Whisper (self-hosted)"
kind = "openai-compatible"
base_url = "http://speaches.example.test:8000/v1"
models = [{ id = "Systran/faster-whisper-small", name = "Whisper small", use = "transcription" }]

[ai.defaults]
transcription = "speech/Systran/faster-whisper-small"
summaries = "vendor/mistral-small-latest"
```

The default's form is `provider/model`, split at the first `/`, so model IDs with slashes in
them work.

## How it's transcribed

- **OpenAI, Mistral and OpenAI-compatible servers**: `POST /audio/transcriptions`. Any server with
  that endpoint works: Speaches (faster-whisper), vLLM, LocalAI, or a gateway such as LiteLLM in
  front of one.
- **Google Gemini**: the audio goes inline with a transcription instruction, in parts of up to 7
  minutes to fit its request size.
- **Long recordings** are cut into parts of about ten minutes, at pauses, and sent one at a time,
  each with the end of the one before as context so names carry over. A part that fails is retried
  three times; after that only that part is sent again when someone presses **Try again**. A job
  interrupted by a server restart picks up where it stopped.
- **Speakers** are labelled only when the model gives them.
- **Several at once**: each server runs up to two jobs on the providers in its config, and beside
  them, for people's own providers, up to two transcriptions and 16 summaries. A person has one job
  running at a time, across servers; their others wait. So a provider someone connected that's slow, or
  never answers, holds up nobody whose meeting runs on yours. If others wait for one of the two places
  for transcriptions, whoever has had one longest gives it up after ten minutes, and goes on later from
  the part it was at. A server that's stopped puts its jobs back for another to take at once.
- **Memory**: a recording is in memory while it's transcribed, so up to four per server: allow for four
  times the usual size of one (below), or of `max_bytes` to be safe.

## Sizes

Recordings are mono speech at 16 kHz, about 11 MB an hour on desktops and in the browser (Opus)
and 15 MB on phones (AAC). [`[attachments] max_bytes`](../reference/config.md#attachments-max-bytes)
(100 MiB) caps one, so about six hours. Uploads (`m4a`, `mp3`, `wav`, `flac`, `ogg`, and `mp4` or
`mov` video, whose sound alone is kept) are checked against the same limit. Raise it together with
your [proxy's body limit](reverse-proxy.md).

## Privacy

- The transcription provider gets the audio; the summary model gets the transcript and the
  person's notes from the meeting, only when they ask for a summary. The meeting's settings say
  which provider each goes to before anything is recorded.
- Calls are recorded in the AI audit log, as for [Ask](ask.md), without the content.
- In an [end-to-end encrypted workspace](e2ee.md) the server can't read the recording. The
  person's device transcribes it with a model kept on the device, or, if an owner allows the
  server's AI to read pages when asked, uploads the audio (or, for a summary, the transcript and
  notes) for that one job; the server seals the result to the person, and their device writes it
  into the page.

## Testing your setup

CI runs this path for real: a Speaches server with faster-whisper's tiny model and a small chat
model on Ollama, both through the OpenAI-compatible connector, transcribing and summarising a
spoken clip (`crates/drusite-ai/tests/selfhosted.rs`). To check yours, open a meeting in the web
app, press **Start transcribing**, then **Stop** and **Summarize**, and watch the meeting's tab bar.
