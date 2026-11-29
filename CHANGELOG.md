# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.4](https://github.com/sugyan/shunsai/compare/v0.1.3...v0.1.4) - 2026-11-29

### Documentation

- say only generated MoveSets are never empty, stop citing an unshipped test, and document Position's Default ([#71](https://github.com/sugyan/shunsai/pull/71))

### Internal

- turn off release-plz's semver check, which cannot build the crate with both slider overrides on ([#69](https://github.com/sugyan/shunsai/pull/69))
- bump release-plz/action to v0.5.148, dropping the git-url-parse that fails to build on Rust 1.100 ([#67](https://github.com/sugyan/shunsai/pull/67))

## [0.1.3](https://github.com/sugyan/shunsai/compare/v0.1.2...v0.1.3) - 2026-11-02

### Added

- add gives_check, which answers whether a move checks without making it (4x faster than make/unmake) ([#60](https://github.com/sugyan/shunsai/pull/60))
- make attackers_to public and add a null move (for SEE and null-move pruning) ([#59](https://github.com/sugyan/shunsai/pull/59))
- expose MAX_LEGAL_MOVES, the move-buffer bound for a position with both kings and no more of any kind than a standard set ([#52](https://github.com/sugyan/shunsai/pull/52))

### Documentation

- promise that key() is stable across releases, and state what do_move and undo_move do not validate ([#52](https://github.com/sugyan/shunsai/pull/52), [#64](https://github.com/sugyan/shunsai/pull/64))
- consolidate decision and design docs into FAQ.md ([#49](https://github.com/sugyan/shunsai/pull/49))

### Fixed

- make Position::new, and so `From<PartialPosition>`, panic on two kings of one colour, which 0.1.2 accepted, so legal_moves never offers a king capture ([#65](https://github.com/sugyan/shunsai/pull/65))
- hash every hand a Hand can hold and refuse the rest at construction, so no capture panics mid-search ([#57](https://github.com/sugyan/shunsai/pull/57))

### Internal

- make the test guards fail on sabotage, and keep one copy of each recorded fact ([#52](https://github.com/sugyan/shunsai/pull/52))
- make the checkout self-contained, so a cloud session can work in it ([#39](https://github.com/sugyan/shunsai/pull/39))

### Performance

- const-evaluate the Zobrist keys, so undo_move's dead XORs can be eliminated (-21.7% on do_undo) ([#37](https://github.com/sugyan/shunsai/pull/37))

## [0.1.2](https://github.com/sugyan/shunsai/compare/v0.1.1...v0.1.2) - 2026-08-16

### Internal

- rename bench-internals to _bench-internals, which docs.rs hides, and run the override backends in CI ([#35](https://github.com/sugyan/shunsai/pull/35))

## [0.1.1](https://github.com/sugyan/shunsai/compare/v0.1.0...v0.1.1) - 2026-08-14

### Documentation

- correct what bounds a release's range and what decides the version, and prune the log ([#34](https://github.com/sugyan/shunsai/pull/34))
- cut the README to what a consumer needs, and put each release fact in the file that owns it ([#31](https://github.com/sugyan/shunsai/pull/31))

## [0.1.0] - 2026-08-13

First release: fully legal shogi move generation on `shogi_core` types.

Everything generated is legal, pawn-drop mate (打ち歩詰め) included, so a caller
never filters what it is handed. Checked against the known perft values through
depth 6 on the initial position, and differential-tested against
`shogi_legality_lite` on random playouts.

### Added

- `Position` — board state with an incrementally maintained Zobrist `key()`, and
  `do_move` / `undo_move`. `do_move` returns an `Undo` that the caller stores and
  hands back, so a `Position` owns nothing on the heap.
- `Position::generate_moves` — the fast path. Yields one `MoveSet` per origin
  square with the destinations still packed as a `Bitboard`, so a caller that only
  counts them never builds a `Move`; returning `ControlFlow::Break` stops the walk.
- `Position::legal_moves` — the allocating convenience wrapper, alongside
  `has_legal_moves` and `in_check`.
- `MoveSet` and `MoveSetIter` — the moves sharing one origin, `Normal` or `Drop`.
  The fields are public, so a caller can filter a set against a target mask
  without materializing it.
- `Bitboard` — the crate's 81-square board set.
- Position accessors: `piece_at`, `side_to_move`, `ply`, `hand`, `king_square`,
  `occupied`, `player_bb`, `piece_kind_bb`.
- `shogi_core` is re-exported, so a consumer needs no separate version of it.

### Notes

- Minimum supported Rust version: **1.88**, set by one let-chain rather than by
  edition 2024.
- `bench-internals`, `slider-naive` and `slider-qugiy` are maintainer-only feature
  flags for A/B measurement and debugging. They are **not** public API and carry no
  stability guarantee; the two backend flags are mutually exclusive.
