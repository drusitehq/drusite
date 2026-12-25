# Search and Ask

## Search

⌘K (Ctrl+K), or **Search** in the sidebar. It searches the open workspace, by words, on the
device, so it works offline. With an embedding model, it also finds pages that say the same thing
in other words (**search by meaning**):

- in a standard workspace, if your server has one;
- in any workspace, with an embedding model you add to **Settings → AI** on this device. Desktops
  build the vectors in the background; phones search with the ones they have.

**By [tag](pages.md#tags)**: type `#` and a few letters, and press Enter on the tag. It goes in front of
what you type, and only pages that have it are found; add more to find pages that have them all.
Without any words, a tag finds all its pages, the newest first. Backspace in an empty search takes
the last one off.

## Ask your notes

**Ask** (⌘J, Ctrl+J) answers a question from your own pages, with a link to each block it used.
Follow-ups keep the conversation's context, and conversations are saved in your account, so every
device has them. Nobody else in a workspace sees your conversations.

- **Choose the model** in Ask's model menu: your server's models, your account's, or one kept on
  this device. [AI models](#ai-models) below says where each runs.
- Answers draw on up to a dozen blocks, chosen by search. A block you can't read is never used.
- **Journal entries are left out** unless you turn on Settings → Journal → **Ask your notes reads
  the journal**.
- If your server has no chat model and you haven't added one, Ask says it isn't set up.

What text goes to which provider is said in the app before you ask, and recorded on the server
for owners to check (never the text itself). In an
[encrypted workspace](encryption.md), Ask finds the blocks on your device and sends just those to
your server's AI for the answer, which keeps none of it. An owner can turn that off in Settings →
AI; then a model kept on your device answers.

## AI models

**Settings → AI** lists three kinds of provider, each with its models:

| | Set up by | Used from | Its key |
|---|---|---|---|
| **Your server's** | Whoever runs the server | Every device and the web app | On the server |
| **Your account's** | You | Every device you sign in on, and the web app | On the server, sealed with your account's own key; only the last four characters are ever shown |
| **This device's** | You, on this device | This device only (not the web app) | On this device only |

Each provider is a vendor's API (Anthropic, OpenAI, Google, Mistral, OpenRouter) or any
OpenAI-compatible server (LiteLLM, Ollama, vLLM, LM Studio, llama.cpp, LocalAI). Pick which
model each feature starts with: chat, meeting transcription and meeting summaries. Your providers
and their keys are never shared with anyone else in a workspace.

On Android 17 and later, reaching an address on your own network (a server at home, such as
`http://192.168.1.20:11434/v1`, or `http://10.0.2.2:<port>` for your computer from the Android
emulator) needs Android's **local network** permission, shown as *nearby devices*. Drusite asks
for it when you save, test or use a provider kept on the device at such an address. Without it,
Android drops the connection, and the provider says it needs the permission: allow it in
**Settings › Apps › Drusite › Permissions**.
