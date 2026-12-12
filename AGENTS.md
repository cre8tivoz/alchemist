# Agent instructions

## Documentation lookups (Context7)

- Before you write Tauri or Rust code, look up the API in Context7. Do not rely on your memory.
- First call the resolve library id tool with the library's full name. Then call the query docs tool with the ID it returns.
- Use these IDs first:
  - `/websites/tauri_app` for Tauri (the docs site, best coverage)
  - `/websites/rs_tauri` for the Rust `tauri` crate
  - `/websites/rs_tokio` for Tokio
  - `/rust-lang/reference` for the Rust language reference
- For other crates, search the crate name. Prefer the docs-site entry over the GitHub repo entry, because it has more code examples.
- Say which library you looked up, so the answer can be checked.
