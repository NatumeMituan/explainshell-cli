# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.1](https://github.com/NatumeMituan/explainshell-cli/compare/v0.3.0...v0.3.1) - 2026-12-27

### Other

- clarify pre-commit doc check in AGENTS.md
- link to shell integration docs in post-install hints
- remove the Rust mention from the README introduction
- highlight Alt-E and streamline the README
- separate installation methods from post-installation setup

## [0.3.0](https://github.com/NatumeMituan/explainshell-cli/compare/v0.2.0...v0.3.0) - 2026-12-27

### Added

- *(builtins)* add shell-aware builtin resolution and Fish support

### Fixed

- parse inherited option sections and bracketed arg placeholders
- *(resolver)* enforce tier-by-tier local-first lookup and cache remote misses

### Other

- clarify pre-commit checks and documentation guidance
- *(agents)* require documentation checks before each commit
- *(release)* include version tag in release workflow run titles
- *(release)* upgrade upload-artifact and download-artifact to Node 24
- fix DeepWiki badge

## [0.2.0](https://github.com/NatumeMituan/explainshell-cli/compare/v0.1.1...v0.2.0) - 2026-12-27

### Added

- add bash/zsh/fish shell integration widget via explain init

### Fixed

- *(manpage)* use Explain Manual header and auto-stamp version and date

### Other

- *(release)* disable rust lib semver check and bump minor on feat
- guide AI agents on documentation and Conventional Commits

## [0.1.1](https://github.com/NatumeMituan/explainshell-cli/compare/v0.1.0...v0.1.1) - 2026-12-26

### Fixed

- disable default file completion in fish and zsh completions
- test stamped manpage output and use canonical brew formula

### Other

- protect published releases and add GitHub App auth for release-plz
- accept static-pie linked musl binaries in release-linux

## [0.1.0](https://github.com/NatumeMituan/explainshell-cli/releases/tag/v0.1.0) - 2026-12-26

### Added

- add explain setup, installer, and automated release pipeline
- auto-fingerprint caches, split remote raw/parsed, and add corpus rebuild
- add explain(1) manpage and manpage subcommand
- rename CLI command from explainshell to explain
- add OS-aware remote manpage fetch (--os, --offline) and corpus fetch
- implement explainshell-cli with local-first cascade, SQLite corpus packs, and Unicode diagram renderer

### Fixed

- parse single-space mandoc .TP options

### Other

- remove explainshell.com from project descriptions
- sync remaining references for fingerprint caches, manpage, and corpus rebuild
- add DeepWiki badge
- add user and developer guides, rewrite README, and add rustdoc comments
- rewrite design docs into concise DESIGN.md and modular docs/ suite
- refine DESIGN.md to reflect as-built v0.1.0 architecture and status
- simplify to MIT license, keep push CI fast on Linux, and upgrade actions to Node 24
