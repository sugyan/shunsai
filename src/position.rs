//! Position management: do/undo moves with incremental Zobrist keys.

use core::fmt;

use shogi_core::{Color, Hand, Move, PartialPosition, Piece, PieceKind, Square, ToUsi};

use crate::bitboard::Bitboard;
use crate::zobrist;

/// What [`Position::undo_move`] needs to restore the position a move was
/// made in, returned by [`Position::do_move`].
///
/// The caller holds it rather than the position: a search already keeps a
/// stack, and a [`Position`] that owned one could not be a plain value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Undo {
    captured: Option<Piece>,
    key: u64,
}

/// A shogi position with fast do/undo and an incrementally maintained
/// Zobrist key.
///
/// The board state is stored redundantly (mailbox + bitboards); moves are
/// assumed to be legal (generate them with [`Position::legal_moves`]).
/// A side may have no king (as in tsume-shogi problems).
///
/// A `Position` is a plain value: it owns nothing on the heap, so cloning it
/// copies and does not allocate.
#[derive(Clone, PartialEq, Eq)]
pub struct Position {
    board: [Option<Piece>; Square::NUM],
    /// One bitboard per [`PieceKind`], both colors together.
    piece_bb: [Bitboard; PieceKind::NUM],
    color_bb: [Bitboard; Color::NUM],
    hands: [Hand; Color::NUM],
    side_to_move: Color,
    ply: u16,
    kings: [Option<Square>; Color::NUM],
    key: u64,
}

impl Position {
    /// Builds a [`Position`] from a [`PartialPosition`].
    ///
    /// # Panics
    ///
    /// If both hands and the board together hold more than 255 of one hand
    /// piece kind, a promoted piece counting as the kind it demotes to. A
    /// capture could then carry a hand past what [`Hand`] can count, so the
    /// position is refused here rather than failing on a later move.
    ///
    /// If one colour has more than one king. [`Position`] tracks a single king
    /// per colour, so move generation would treat the others as ordinary
    /// pieces, and offer to capture them with a move [`Position::do_move`]
    /// cannot make.
    pub fn new(partial: PartialPosition) -> Self {
        let hands = [
            partial.hand_of_a_player(Color::Black),
            partial.hand_of_a_player(Color::White),
        ];
        let mut position = Self {
            board: [None; Square::NUM],
            piece_bb: [Bitboard::EMPTY; PieceKind::NUM],
            color_bb: [Bitboard::EMPTY; Color::NUM],
            hands,
            side_to_move: partial.side_to_move(),
            ply: partial.ply(),
            kings: [None; Color::NUM],
            key: 0,
        };
        for square in Square::all() {
            if let Some(piece) = partial.piece_at(square) {
                position.put_piece(square, piece);
            }
        }
        for color in Color::all() {
            let kings = position.piece_bb[PieceKind::King.array_index()]
                & position.color_bb[color.array_index()];
            assert!(kings.count() <= 1, "more than one {color:?} king");
        }
        for piece_kind in Hand::all_hand_pieces() {
            // Moves only carry pieces between the board and the hands, so
            // this total bounds every hand this position can reach, and the
            // key table has to cover it.
            let on_board = position.piece_bb[piece_kind.array_index()].count()
                + piece_kind.promote().map_or(0, |promoted| {
                    position.piece_bb[promoted.array_index()].count()
                });
            let in_hands: u32 = hands
                .iter()
                .map(|hand| u32::from(hand.count(piece_kind).unwrap_or(0)))
                .sum();
            assert!(
                on_board + in_hands <= zobrist::MAX_HAND_COUNT as u32,
                "more than {} of {piece_kind:?} across the board and both hands",
                zobrist::MAX_HAND_COUNT
            );
        }
        for color in Color::all() {
            for piece_kind in Hand::all_hand_pieces() {
                let count = hands[color.array_index()].count(piece_kind).unwrap_or(0);
                for i in 1..=count {
                    position.key ^= zobrist::hand_key(color, piece_kind, i);
                }
            }
        }
        if position.side_to_move == Color::White {
            position.key ^= zobrist::side_key();
        }
        position
    }

    /// The initial position.
    pub fn startpos() -> Self {
        Self::new(PartialPosition::startpos())
    }

    /// The piece on `square`, if any.
    #[inline(always)]
    pub fn piece_at(&self, square: Square) -> Option<Piece> {
        self.board[square.array_index()]
    }

    /// The player to move.
    #[inline(always)]
    pub fn side_to_move(&self) -> Color {
        self.side_to_move
    }

    /// The current ply (1 at the start of a game).
    #[inline(always)]
    pub fn ply(&self) -> u16 {
        self.ply
    }

    /// The hand of `color`.
    #[inline(always)]
    pub fn hand(&self, color: Color) -> Hand {
        self.hands[color.array_index()]
    }

    /// The square of `color`'s king, if it is on the board.
    #[inline(always)]
    pub fn king_square(&self, color: Color) -> Option<Square> {
        self.kings[color.array_index()]
    }

    /// The Zobrist key (board, hands and side to move).
    ///
    /// The mapping from position to key is stable across releases, so keys
    /// may be stored and compared across versions of this crate.
    #[inline(always)]
    pub fn key(&self) -> u64 {
        self.key
    }

    /// The squares occupied by pieces of either color.
    #[inline(always)]
    pub fn occupied(&self) -> Bitboard {
        self.color_bb[0] | self.color_bb[1]
    }

    /// The squares occupied by `color`'s pieces.
    #[inline(always)]
    pub fn player_bb(&self, color: Color) -> Bitboard {
        self.color_bb[color.array_index()]
    }

    /// The squares occupied by pieces of `piece_kind`, either color.
    #[inline(always)]
    pub fn piece_kind_bb(&self, piece_kind: PieceKind) -> Bitboard {
        self.piece_bb[piece_kind.array_index()]
    }

    /// Makes `mv` on the board. `mv` must be legal in this position.
    ///
    /// Returns what [`Position::undo_move`] needs to take it back. Moves and
    /// null moves ([`Position::do_null_move`]) are undone in the reverse of
    /// the order they were made, each move with its own [`Undo`].
    ///
    /// ⚠️ An illegal `mv` is not validated: it may panic, and otherwise
    /// corrupts the position silently. Debug builds also catch a piece of the
    /// wrong colour, a capture of one's own piece, and a drop onto an
    /// occupied square.
    pub fn do_move(&mut self, mv: Move) -> Undo {
        let side = self.side_to_move;
        let captured = match mv {
            Move::Normal { to, .. } => self.piece_at(to),
            Move::Drop { .. } => None,
        };
        let undo = Undo {
            captured,
            key: self.key,
        };
        match mv {
            Move::Normal { from, to, promote } => {
                let piece = self.piece_at(from).expect("do_move: no piece to move");
                debug_assert_eq!(piece.color(), side);
                if let Some(captured) = captured {
                    debug_assert_ne!(captured.color(), side);
                    self.remove_piece(to, captured);
                    let piece_kind = captured.piece_kind();
                    self.add_to_hand(side, piece_kind.unpromote().unwrap_or(piece_kind));
                }
                self.remove_piece(from, piece);
                let placed = if promote {
                    piece.promote().expect("do_move: piece cannot promote")
                } else {
                    piece
                };
                self.put_piece(to, placed);
            }
            Move::Drop { piece, to } => {
                debug_assert_eq!(piece.color(), side);
                debug_assert!(self.piece_at(to).is_none());
                self.remove_from_hand(side, piece.piece_kind());
                self.put_piece(to, piece);
            }
        }
        self.side_to_move = side.flip();
        self.key ^= zobrist::side_key();
        self.ply = self.ply.wrapping_add(1);
        undo
    }

    /// Undoes `mv`, the last move made with [`Position::do_move`], using the
    /// [`Undo`] that call returned.
    ///
    /// ⚠️ A mismatched `mv`/[`Undo`] pair, or a null move still in effect, is
    /// not validated: it may panic, and otherwise corrupts the position
    /// silently. Debug builds catch more, such as a move taken back for the
    /// wrong side, which is what a null move still in effect causes.
    pub fn undo_move(&mut self, mv: Move, undo: Undo) {
        let side = self.side_to_move.flip();
        match mv {
            Move::Normal { from, to, promote } => {
                let placed = self.piece_at(to).expect("undo_move: no piece to put back");
                debug_assert_eq!(placed.color(), side, "undo_move: not the last move made");
                self.remove_piece(to, placed);
                let piece = if promote {
                    placed
                        .unpromote()
                        .expect("undo_move: piece was not promoted")
                } else {
                    placed
                };
                self.put_piece(from, piece);
                if let Some(captured) = undo.captured {
                    let piece_kind = captured.piece_kind();
                    self.remove_from_hand(side, piece_kind.unpromote().unwrap_or(piece_kind));
                    self.put_piece(to, captured);
                }
            }
            Move::Drop { piece, to } => {
                debug_assert_eq!(piece.color(), side, "undo_move: not the last move made");
                self.remove_piece(to, piece);
                self.add_to_hand(side, piece.piece_kind());
            }
        }
        self.side_to_move = side;
        self.ply = self.ply.wrapping_sub(1);
        // Cheaper than reversing every XOR above.
        self.key = undo.key;
    }

    /// Passes the turn: the other player is to move, and nothing else
    /// changes — for null-move pruning, or to ask what the opponent
    /// threatens. Taken back with [`Position::undo_null_move`].
    ///
    /// The key becomes that of the same board with the other player to move.
    /// [`Position::ply`] does not change, since a pass is not a move of the
    /// game.
    ///
    /// ⚠️ The side to move must not be in check: passing would leave its king
    /// en prise. Checked only by a `debug_assert!`.
    pub fn do_null_move(&mut self) {
        debug_assert!(
            !self.in_check(),
            "do_null_move: the side to move is in check"
        );
        self.side_to_move = self.side_to_move.flip();
        self.key ^= zobrist::side_key();
    }

    /// Undoes the last [`Position::do_null_move`], in the order
    /// [`Position::do_move`] states.
    ///
    /// ⚠️ A call that does not match a `do_null_move` is not checked and
    /// corrupts the position silently.
    pub fn undo_null_move(&mut self) {
        self.side_to_move = self.side_to_move.flip();
        self.key ^= zobrist::side_key();
    }

    /// This position with `piece` dropped on `to`. The drop must be legal
    /// apart from any pawn-drop-mate rule.
    ///
    /// Exists so move generation can simulate a drop without disturbing the
    /// position it was asked about. The result is a position, not a
    /// continuation: the caller only asks it a question and drops it, so
    /// nothing is returned with which to take the drop back.
    pub(crate) fn with_drop(&self, piece: Piece, to: Square) -> Self {
        // `position_after_drop_matches_do_move` holds this to `do_move`.
        let mut next = self.clone();
        let side = next.side_to_move;
        debug_assert_eq!(piece.color(), side);
        debug_assert!(next.piece_at(to).is_none());
        next.remove_from_hand(side, piece.piece_kind());
        next.put_piece(to, piece);
        next.side_to_move = side.flip();
        next.key ^= zobrist::side_key();
        next.ply = next.ply.wrapping_add(1);
        next
    }

    fn put_piece(&mut self, square: Square, piece: Piece) {
        let (piece_kind, color) = piece.to_parts();
        debug_assert!(self.board[square.array_index()].is_none());
        self.board[square.array_index()] = Some(piece);
        let single = Bitboard::single(square);
        self.piece_bb[piece_kind.array_index()] |= single;
        self.color_bb[color.array_index()] |= single;
        if piece_kind == PieceKind::King {
            self.kings[color.array_index()] = Some(square);
        }
        self.key ^= zobrist::board_key(piece, square);
    }

    fn remove_piece(&mut self, square: Square, piece: Piece) {
        let (piece_kind, color) = piece.to_parts();
        debug_assert_eq!(self.board[square.array_index()], Some(piece));
        self.board[square.array_index()] = None;
        let single = Bitboard::single(square);
        self.piece_bb[piece_kind.array_index()] ^= single;
        self.color_bb[color.array_index()] ^= single;
        if piece_kind == PieceKind::King {
            self.kings[color.array_index()] = None;
        }
        self.key ^= zobrist::board_key(piece, square);
    }

    fn add_to_hand(&mut self, color: Color, piece_kind: PieceKind) {
        let hand = &mut self.hands[color.array_index()];
        *hand = hand.added(piece_kind).expect("not a hand piece");
        let count = hand.count(piece_kind).expect("not a hand piece");
        self.key ^= zobrist::hand_key(color, piece_kind, count);
    }

    fn remove_from_hand(&mut self, color: Color, piece_kind: PieceKind) {
        let hand = &mut self.hands[color.array_index()];
        let count = hand.count(piece_kind).expect("not a hand piece");
        debug_assert!(count > 0);
        *hand = hand.removed(piece_kind).expect("hand underflow");
        self.key ^= zobrist::hand_key(color, piece_kind, count);
    }
}

impl fmt::Debug for Position {
    /// Draws the board as seen by Black, with USI piece letters.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for rank in 1..=9 {
            for file in (1..=9).rev() {
                let square = Square::new(file, rank).unwrap();
                match self.piece_at(square) {
                    Some(piece) => {
                        let usi = piece.to_usi_owned();
                        write!(f, "{:>3}", usi)?;
                    }
                    None => write!(f, "  .")?,
                }
            }
            writeln!(f)?;
        }
        let hand_string = |hand: Hand| {
            let mut s = String::new();
            for piece_kind in Hand::all_hand_pieces() {
                let count = hand.count(piece_kind).unwrap_or(0);
                if count > 0 {
                    let usi = Piece::new(piece_kind, Color::Black).to_usi_owned();
                    s.push_str(&format!("{usi}{count} "));
                }
            }
            s.trim_end().to_owned()
        };
        writeln!(
            f,
            "hands: [B: [{}], W: [{}]]",
            hand_string(self.hands[0]),
            hand_string(self.hands[1])
        )?;
        write!(
            f,
            "side: {:?}, ply: {}, key: {:016x}",
            self.side_to_move, self.ply, self.key
        )
    }
}

impl Default for Position {
    /// The initial position, as [`Position::startpos`].
    fn default() -> Self {
        Self::startpos()
    }
}

impl From<PartialPosition> for Position {
    /// Builds the position with [`Position::new`], and panics where it does.
    fn from(partial: PartialPosition) -> Self {
        Self::new(partial)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mv(from: (u8, u8), to: (u8, u8), promote: bool) -> Move {
        Move::Normal {
            from: Square::new(from.0, from.1).unwrap(),
            to: Square::new(to.0, to.1).unwrap(),
            promote,
        }
    }

    #[test]
    fn startpos_basics() {
        let position = Position::startpos();
        assert_eq!(position.side_to_move(), Color::Black);
        assert_eq!(position.ply(), 1);
        assert_eq!(position.occupied().count(), 40);
        assert_eq!(
            position.piece_at(Square::new(7, 7).unwrap()),
            Some(Piece::new(PieceKind::Pawn, Color::Black))
        );
        assert_eq!(
            position.king_square(Color::Black),
            Some(Square::new(5, 9).unwrap())
        );
        assert_eq!(
            position.king_square(Color::White),
            Some(Square::new(5, 1).unwrap())
        );
        assert_eq!(position.piece_kind_bb(PieceKind::Pawn).count(), 18);
    }

    #[test]
    fn do_undo_restores_everything() {
        // 7g7f 3c3d 8h2b+ (bishop exchange) 3a2b, then B*4e.
        let moves = [
            mv((7, 7), (7, 6), false),
            mv((3, 3), (3, 4), false),
            mv((8, 8), (2, 2), true),
            mv((3, 1), (2, 2), false),
            Move::Drop {
                piece: Piece::new(PieceKind::Bishop, Color::Black),
                to: Square::new(4, 5).unwrap(),
            },
        ];
        let mut position = Position::startpos();
        let mut snapshots = vec![position.clone()];
        let mut undos = Vec::new();
        for &m in &moves {
            undos.push(position.do_move(m));
            snapshots.push(position.clone());
        }
        // The bishop exchange put a bishop in each hand; Black dropped theirs.
        assert_eq!(
            position.hand(Color::Black).count(PieceKind::Bishop),
            Some(0)
        );
        assert_eq!(
            position.hand(Color::White).count(PieceKind::Bishop),
            Some(1)
        );
        for &m in moves.iter().rev() {
            assert_eq!(&position, snapshots.last().unwrap());
            snapshots.pop();
            position.undo_move(m, undos.pop().unwrap());
        }
        assert_eq!(&position, &snapshots[0]);
        assert_eq!(position, Position::startpos());
    }

    #[test]
    fn transposition_same_key() {
        let mut a = Position::startpos();
        for m in [
            mv((7, 7), (7, 6), false),
            mv((3, 3), (3, 4), false),
            mv((2, 7), (2, 6), false),
        ] {
            a.do_move(m);
        }
        let mut b = Position::startpos();
        for m in [
            mv((2, 7), (2, 6), false),
            mv((3, 3), (3, 4), false),
            mv((7, 7), (7, 6), false),
        ] {
            b.do_move(m);
        }
        assert_eq!(a.key(), b.key());
        assert_ne!(a.key(), Position::startpos().key());
    }

    /// `with_drop` must reach exactly the position `do_move` reaches, for
    /// every hand piece on every empty square it may legally occupy.
    /// `PartialEq` compares every field, so this catches a step that
    /// `do_move`'s drop path gains and `with_drop`'s tail does not.
    #[test]
    fn position_after_drop_matches_do_move() {
        // Two positions with pieces of both colors in hand: a fresh game
        // after a bishop exchange, and the max-moves position.
        let mut exchanged = Position::startpos();
        for m in [
            mv((7, 7), (7, 6), false),
            mv((3, 3), (3, 4), false),
            mv((8, 8), (2, 2), true),
            mv((3, 1), (2, 2), false),
        ] {
            exchanged.do_move(m);
        }
        let maxmoves = Position::new(
            <PartialPosition as shogi_usi_parser::FromUsi>::from_usi(
                "sfen R8/2K1S1SSk/4B4/9/9/9/9/9/1L1L1L3 b RBGSNLP3g3n17p 1",
            )
            .unwrap(),
        );
        let mut checked = 0;
        for position in [exchanged, maxmoves] {
            let side = position.side_to_move();
            for piece_kind in Hand::all_hand_pieces() {
                if position.hand(side).count(piece_kind).unwrap_or(0) == 0 {
                    continue;
                }
                let piece = Piece::new(piece_kind, side);
                for to in Square::all() {
                    if position.piece_at(to).is_some() {
                        continue;
                    }
                    // Skip only squares a drop could never occupy at all
                    // (a piece with no move left); nifu and pawn-drop mate
                    // do not affect the resulting position, so they need no
                    // filtering here.
                    if crate::tables::forced_promotion_zone(piece).contains(to) {
                        continue;
                    }
                    let mut expected = position.clone();
                    expected.do_move(Move::Drop { piece, to });
                    assert_eq!(
                        position.with_drop(piece, to),
                        expected,
                        "with_drop disagrees for {piece:?} to {to:?}"
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 100, "test covered only {checked} drops");
    }

    /// The simulated position is complete, not a half-built one good only
    /// for the legality question it was made to answer: it can be played on
    /// and taken back like any other.
    #[test]
    fn with_drop_result_can_be_played_on() {
        let bishop = Piece::new(PieceKind::Bishop, Color::White);
        let square = Square::new(5, 5).unwrap();
        // White is to move after 7g7f, but has nothing in hand yet.
        let mut with_hand = Position::startpos();
        with_hand.do_move(mv((7, 7), (7, 6), false));
        with_hand.add_to_hand(Color::White, PieceKind::Bishop);
        let mut next = with_hand.with_drop(bishop, square);
        assert_eq!(next.piece_at(square), Some(bishop));
        assert_eq!(next.side_to_move(), Color::Black);
        let advance = mv((2, 7), (2, 6), false);
        let undo = next.do_move(advance);
        next.undo_move(advance, undo);
        assert_eq!(next, with_hand.with_drop(bishop, square));
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "the side to move is in check")]
    fn null_move_in_check_panics_in_debug_builds() {
        // 5i king in check from a white rook on 5e.
        let mut partial = PartialPosition::empty();
        for (file, rank, piece_kind, color) in [
            (5, 9, PieceKind::King, Color::Black),
            (5, 5, PieceKind::Rook, Color::White),
            (5, 1, PieceKind::King, Color::White),
        ] {
            partial.piece_set(
                Square::new(file, rank).unwrap(),
                Some(Piece::new(piece_kind, color)),
            );
        }
        Position::new(partial).do_null_move();
    }

    /// `undo_move` with a null move still in effect would take the move back
    /// for the wrong side; the board-move arm.
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "undo_move: not the last move made")]
    fn undo_move_under_a_null_move_panics_in_debug_builds() {
        let mut position = Position::startpos();
        let advance = mv((7, 7), (7, 6), false);
        let undo = position.do_move(advance);
        position.do_null_move();
        position.undo_move(advance, undo);
    }

    /// The same for the drop arm.
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "undo_move: not the last move made")]
    fn undo_drop_under_a_null_move_panics_in_debug_builds() {
        // After the bishop exchange, Black has a bishop in hand.
        let mut position = Position::startpos();
        for m in [
            mv((7, 7), (7, 6), false),
            mv((3, 3), (3, 4), false),
            mv((8, 8), (2, 2), true),
            mv((3, 1), (2, 2), false),
        ] {
            position.do_move(m);
        }
        let drop = Move::Drop {
            piece: Piece::new(PieceKind::Bishop, Color::Black),
            to: Square::new(4, 5).unwrap(),
        };
        let undo = position.do_move(drop);
        position.do_null_move();
        position.undo_move(drop, undo);
    }

    #[test]
    fn promotion_and_capture_key_consistency() {
        // Reaching the same position via do_move vs. from a PartialPosition
        // must produce the same key.
        let moves = [
            mv((7, 7), (7, 6), false),
            mv((3, 3), (3, 4), false),
            mv((8, 8), (2, 2), true),
        ];
        let mut position = Position::startpos();
        let mut partial = PartialPosition::startpos();
        for &m in &moves {
            position.do_move(m);
            partial.make_move(m).unwrap();
        }
        let rebuilt = Position::new(partial);
        assert_eq!(position.key(), rebuilt.key());
        assert_eq!(position, rebuilt);
    }

    /// Pins the position-to-key **composition** where no other absolute key
    /// reaches it: pieces other than kings on the board, the White-to-move
    /// term, and White's hand. `the_draw_order_is_fixed` pins the table, and
    /// the rebuild comparisons share both table and composition with what
    /// they compare against, so a consistent change passes them all.
    #[test]
    fn startpos_key_is_stable() {
        assert_eq!(Position::startpos().key(), 0xb360_d0a3_3ad0_e6a7);

        let with_hands = Position::new(
            <PartialPosition as shogi_usi_parser::FromUsi>::from_usi(
                "sfen 4k4/9/9/9/9/9/9/9/4K4 w 3P2g 1",
            )
            .unwrap(),
        );
        assert_eq!(with_hands.side_to_move(), Color::White);
        assert_eq!(
            with_hands.hand(Color::Black).count(PieceKind::Pawn),
            Some(3)
        );
        assert_eq!(
            with_hands.hand(Color::White).count(PieceKind::Gold),
            Some(2)
        );
        assert_eq!(with_hands.key(), 0x385d_164d_f479_e4a3);
    }

    /// Issue #56's first reachability path: a hand deeper than a standard set
    /// can fill was a release-mode index out of bounds in the seeding loop.
    /// The key is asserted rather than only the absence of a panic, so a
    /// seeding loop that stopped short would still fail.
    #[test]
    fn a_hand_above_the_standard_count_constructs_and_hashes() {
        let mut partial = PartialPosition::empty();
        partial.piece_set(
            Square::new(5, 1).unwrap(),
            Some(Piece::new(PieceKind::King, Color::White)),
        );
        partial.piece_set(
            Square::new(5, 9).unwrap(),
            Some(Piece::new(PieceKind::King, Color::Black)),
        );
        let hand = partial.hand_of_a_player_mut(Color::Black);
        for _ in 0..19 {
            *hand = hand.added(PieceKind::Pawn).unwrap();
        }

        let position = Position::new(partial);
        let pawns = position.hand(Color::Black).count(PieceKind::Pawn).unwrap();
        assert_eq!(pawns, 19);
        assert!(usize::from(pawns) > zobrist::STANDARD_HAND_COUNT);
        assert_eq!(position.key(), 0x4a5e_f33a_a5c6_ea18);
    }

    /// Black holding `held` pawns, with one more White pawn that Black's
    /// rook can take.
    fn one_pawn_short_of(held: u8) -> PartialPosition {
        let mut partial = PartialPosition::empty();
        for (file, rank, piece_kind, color) in [
            (5, 1, PieceKind::King, Color::White),
            (5, 4, PieceKind::Pawn, Color::White),
            (5, 5, PieceKind::Rook, Color::Black),
            (5, 9, PieceKind::King, Color::Black),
        ] {
            partial.piece_set(
                Square::new(file, rank).unwrap(),
                Some(Piece::new(piece_kind, color)),
            );
        }
        let hand = partial.hand_of_a_player_mut(Color::Black);
        for _ in 0..held {
            *hand = hand.added(PieceKind::Pawn).unwrap();
        }
        partial
    }

    /// Takes the pawn [`one_pawn_short_of`] leaves on the board, checks the
    /// key is still the key of the position the capture reached, and returns
    /// how many pawns the hand then holds.
    fn capture_one_more_pawn(held: u8) -> u8 {
        let partial = one_pawn_short_of(held);
        let mut position = Position::new(partial.clone());
        assert_eq!(
            position.hand(Color::Black).count(PieceKind::Pawn),
            Some(held)
        );

        // One this crate itself hands a caller, not a move written to reach
        // the count.
        let capture = mv((5, 5), (5, 4), false);
        assert!(position.legal_moves().contains(&capture));

        let undo = position.do_move(capture);
        assert_eq!(
            undo.captured,
            Some(Piece::new(PieceKind::Pawn, Color::White))
        );
        let mut after = partial.clone();
        after.make_move(capture).unwrap();
        assert_eq!(position, Position::new(after));

        let pawns = position.hand(Color::Black).count(PieceKind::Pawn).unwrap();
        position.undo_move(capture, undo);
        assert_eq!(position, Position::new(partial));
        pawns
    }

    /// Issue #56's second path, and the one that reached a search: a hand at
    /// the standard set's limit with one more of that kind still on the
    /// board. Nothing is malformed, so the position constructs and hashes,
    /// and the capture crosses the limit.
    #[test]
    fn a_capture_past_the_standard_count_keeps_the_key_a_function_of_the_position() {
        let pawns = capture_one_more_pawn(zobrist::STANDARD_HAND_COUNT as u8);
        assert!(usize::from(pawns) > zobrist::STANDARD_HAND_COUNT);
    }

    /// The same capture into the table's last entry.
    #[test]
    fn a_capture_to_the_last_count_keeps_the_key_a_function_of_the_position() {
        let last = zobrist::MAX_HAND_COUNT as u8;
        assert_eq!(capture_one_more_pawn(last - 1), last);
    }

    /// Past 255 of a kind, some capture carries a hand past what [`Hand`]
    /// counts, and `undo_move` fails on the wrapped count; refused while
    /// nothing has been played. Every term of the total is needed to reach
    /// 256 here — both hands, a pawn and a promoted pawn — so leaving any one
    /// of them out of the check accepts this position.
    #[test]
    #[should_panic(expected = "more than 255 of Pawn")]
    fn a_kind_past_the_last_count_is_refused_at_construction() {
        let mut partial = PartialPosition::empty();
        for (file, rank, piece_kind, color) in [
            (5, 1, PieceKind::King, Color::White),
            (5, 4, PieceKind::Pawn, Color::White),
            (4, 4, PieceKind::ProPawn, Color::White),
            (5, 9, PieceKind::King, Color::Black),
        ] {
            partial.piece_set(
                Square::new(file, rank).unwrap(),
                Some(Piece::new(piece_kind, color)),
            );
        }
        for (color, held) in [(Color::Black, 200), (Color::White, 54)] {
            let hand = partial.hand_of_a_player_mut(color);
            for _ in 0..held {
                *hand = hand.added(PieceKind::Pawn).unwrap();
            }
        }
        Position::new(partial);
    }

    /// Issue #62: two kings of `color` and nothing else, Black to move. A
    /// check of the kings' total accepts both colours' fixtures, and a check
    /// of one colour only, or of one side to move only, accepts one of them.
    fn two_kings_of(color: Color) {
        let mut partial = PartialPosition::empty();
        for file in [9, 1] {
            partial.piece_set(
                Square::new(file, 1).unwrap(),
                Some(Piece::new(PieceKind::King, color)),
            );
        }
        Position::new(partial);
    }

    #[test]
    #[should_panic(expected = "more than one White king")]
    fn two_white_kings_are_refused_at_construction() {
        two_kings_of(Color::White);
    }

    #[test]
    #[should_panic(expected = "more than one Black king")]
    fn two_black_kings_are_refused_at_construction() {
        two_kings_of(Color::Black);
    }

    /// The one condition `add_to_hand`'s `expect` can report: a captured king,
    /// which `unpromote` leaves a king.
    #[test]
    #[should_panic(expected = "not a hand piece")]
    fn capturing_a_king_names_the_condition() {
        let mut partial = PartialPosition::empty();
        partial.piece_set(
            Square::new(5, 4).unwrap(),
            Some(Piece::new(PieceKind::King, Color::White)),
        );
        partial.piece_set(
            Square::new(5, 5).unwrap(),
            Some(Piece::new(PieceKind::Rook, Color::Black)),
        );
        Position::new(partial).do_move(mv((5, 5), (5, 4), false));
    }
}
