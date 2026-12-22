//! Search by meaning: turns text into vectors, so that texts with close
//! meanings can be found from each other. Everything runs on this Mac.

mod model;
mod model_files;
mod pieces;
mod tokenizer;

pub use model::{MeaningModel, MeaningVector, VECTOR_LEN};
pub use model_files::{default_model_dir, ModelFiles};
pub use pieces::{cut_into_pieces, Piece, PieceKey};
