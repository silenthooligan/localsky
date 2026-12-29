# AI explanations (optional)

This feature is off until you set it up. It writes a short explanation of the current watering decision in plain words. It never decides anything: LocalSky plans the watering and opens the valves with fixed rules, with or without it.

## Turn it on

1. Open <kbd>Settings</kbd>, **AI explanations**.
2. Choose the **Provider**: **Whatever runs on this machine** finds Ollama or llama.cpp by itself. The others are a server on your own network, or an online service with the OpenAI interface.
3. Enter the **Base URL** and the **Model**, and the **API key** if the service needs one.
4. Save.

> [!NOTE]
> A model on your own network keeps everything at home. An online service receives the text LocalSky sends for the explanation, and it may cost money.

To turn it off, set **Provider** to **Off**.

## What you get

- An explanation of the current decision, kept for about five minutes.
- Notes about figures that do not fit together. They are only hints.

Programs read them at `GET /api/v1/irrigation/explanation` and `GET /api/v1/irrigation/anomalies`. Neither is a record of why a past run happened; [History](history.md) is.

If the model does not answer, LocalSky shows its own reasons as always. You cannot chat with LocalSky.

## Your own AI tool

To let an assistant or agent read LocalSky, use the API. See [Connect an AI tool](ai-integrations.md).
