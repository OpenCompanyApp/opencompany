//! Deployment environment names for provider defaults.

/// Default provider when an agent brain and the installation override are absent.
pub(crate) const DEFAULT_AGENT_PROVIDER: &str = "z";

/// Provider, key environment variable and endpoint environment variable.
pub(crate) const PROVIDER_ENVIRONMENT: [(&str, &str, &str); 13] = [
    ("anthropic", "ANTHROPIC_API_KEY", "ANTHROPIC_URL"),
    ("cohere", "COHERE_API_KEY", "COHERE_URL"),
    ("deepseek", "DEEPSEEK_API_KEY", "DEEPSEEK_URL"),
    ("gemini", "GEMINI_API_KEY", "GEMINI_URL"),
    ("groq", "GROQ_API_KEY", "GROQ_URL"),
    ("mistral", "MISTRAL_API_KEY", "MISTRAL_URL"),
    ("ollama", "OLLAMA_API_KEY", "OLLAMA_URL"),
    ("openai", "OPENAI_API_KEY", "OPENAI_URL"),
    ("openrouter", "OPENROUTER_API_KEY", "OPENROUTER_URL"),
    ("perplexity", "PERPLEXITY_API_KEY", "PERPLEXITY_URL"),
    ("xai", "XAI_API_KEY", "XAI_URL"),
    ("z", "ZAI_API_KEY", "Z_URL"),
    ("z-api", "ZAI_API_KEY", "Z_API_URL"),
];
