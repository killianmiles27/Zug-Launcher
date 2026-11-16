# AI & BYOK

## Providers

| Provider | API style | Base URL | Auth | Streaming | Tool calling | Vision | Notes |
|---|---|---|---|---|---|---|---|
| OpenAI | Responses API + Chat Completions | https://api.openai.com/v1 | Bearer key | Yes | Yes | Yes | Reasoning effort param for o-series/GPT-5 family. |
| Anthropic | Messages API | https://api.anthropic.com/v1 | x-api-key + anthropic-version | Yes | Yes | Yes | Extended thinking budget; prompt caching for long chats. |
| Google Gemini | generateContent / streamGenerateContent | https://generativelanguage.googleapis.com/v1beta | API key | Yes | Yes | Yes | Also OpenAI-compatible endpoint available. |
| OpenRouter | OpenAI-compatible | https://openrouter.ai/api/v1 | Bearer key | Yes | Model-dependent | Model-dependent | Whole catalog via one key; fetch /models for picker. |
| Groq / Mistral / xAI / DeepSeek / Together / Fireworks | OpenAI-compatible | provider base_url | Bearer key | Yes | Model-dependent | Model-dependent | Generic adapter. |
| Azure OpenAI | OpenAI-compatible (deployment URL + api-version) | https://<res>.openai.azure.com | api-key header | Yes | Yes | Yes | Deployment name instead of model id. |
| Ollama (local) | Native /api/chat + OpenAI-compatible | http://localhost:11434 | none | Yes | Model-dependent | Model-dependent | Auto-detect running Ollama + list models. |
| LM Studio / llama.cpp / vLLM (local) | OpenAI-compatible | http://localhost:1234/v1 etc. | none | Yes | Model-dependent | Model-dependent | Auto-probe common ports. |
| Any custom endpoint | OpenAI-compatible | user-defined | Bearer / custom header | Yes | declare | declare | Abilities declared like Raycast's providers.yaml. |

## Rules

| Rule | Detail |
|---|---|
| No account, no subscription | Every AI feature works with any configured key. Raycast v2 needs Pro for BYOK, custom providers and local models. |
| Direct, never proxied | Requests go device → provider. Raycast routes OpenAI/Anthropic/Google BYOK through its servers. |
| Keys at rest | Windows Credential Manager (DPAPI-backed) via keyring crate; never in config files; 'Verify' button pings /models. |
| Tab → Quick AI | Tab always opens Quick AI from root search; query carries over; Esc back to root with query intact. |
| Quick AI layout | Same window, same size: prompt row at top, streamed answer below, footer = model chip · Paste (Enter) · Actions (Ctrl+K). |
| Fallbacks | If a provider errors (429/5xx), offer one-key retry on another configured model. |
| Cost meter | Tokens and $ per message from usage fields + per-model price table in providers.toml. |
| Privacy toggles | Per-provider 'never send screenshots/selection'; local-only mode (Ollama only). |
