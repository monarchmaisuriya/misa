//! Runs the search model.

use std::path::Path;

use anyhow::{ensure, Context, Result};
use ort::execution_providers::CPUExecutionProvider;
use ort::session::{
    builder::{GraphOptimizationLevel, SessionBuilder},
    Session,
};
use ort::value::Tensor;
use tokenizers::{EncodeOptions, Override, Tokenizer, TruncationParams};

use crate::model_files::ModelFiles;

/// How many numbers a vector has.
pub const VECTOR_LEN: usize = 384;

/// The model reads at most this many tokens of a text.
const MAX_TOKENS: usize = 512;
/// Processor threads for one run. Recording must stay smooth meanwhile.
const THREADS: usize = 2;

/// The direction of a text's meaning, one byte per number. Only the angle
/// between two vectors matters, so each is scaled to use the full byte range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeaningVector(pub Vec<u8>);

impl MeaningVector {
    fn from_floats(values: &[f32]) -> Self {
        let largest = values.iter().fold(f32::MIN_POSITIVE, |m, v| m.max(v.abs()));
        let bytes = values
            .iter()
            .map(|v| (v / largest * 127.0).round() as i8 as u8)
            .collect();
        Self(bytes)
    }
}

pub struct MeaningModel {
    session: Session,
    tokenizer: Tokenizer,
    options: EncodeOptions,
}

impl MeaningModel {
    /// Names the model and the form of its vectors. Vectors with different
    /// names cannot be compared.
    pub const ID: &'static str = "granite-embedding-97m-multilingual-r2@d0638e6c/f32/384i8";

    pub fn load(files: &ModelFiles) -> Result<Self> {
        let tokenizer = tokenizers::from_file(files.tokenizer())
            .map_err(|error| anyhow::anyhow!("{error}"))
            .context("could not read the search model's tokenizer")?;
        let session = session_builder()?
            .with_optimization_level(GraphOptimizationLevel::Level3)?
            .commit_from_file(files.model())
            .context("could not load the search model")?;

        let mut truncation = TruncationParams::default();
        truncation.max_length = MAX_TOKENS;
        let mut options = EncodeOptions::default();
        options.truncation = Override::With(truncation);
        Ok(Self {
            session,
            tokenizer,
            options,
        })
    }

    /// The vector of one text. Several texts at once would be padded to the
    /// longest one, which measured slower and needs more memory.
    pub fn embed(&mut self, text: &str) -> Result<MeaningVector> {
        let encodings = self
            .tokenizer
            .encode(vec![text.to_string()], &self.options)
            .wait()
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        let encoding = encodings.first().context("the tokenizer returned nothing")?;
        let ids: Vec<i64> = encoding.ids().iter().map(|&id| i64::from(id)).collect();

        let shape = [1, ids.len()];
        let mask = vec![1i64; ids.len()];
        let outputs = self.session.run(ort::inputs![
            "input_ids" => Tensor::from_array((shape, ids))?,
            "attention_mask" => Tensor::from_array((shape, mask))?,
        ])?;
        let (_, values) = outputs["last_hidden_state"].try_extract_tensor::<f32>()?;
        ensure!(
            values.len() == shape[1] * VECTOR_LEN,
            "the search model returned {} numbers, expected {}",
            values.len(),
            shape[1] * VECTOR_LEN
        );
        // This model puts the meaning of the whole text in its first token.
        Ok(MeaningVector::from_floats(&values[..VECTOR_LEN]))
    }
}

fn session_builder() -> Result<SessionBuilder> {
    Ok(Session::builder()?
        .with_intra_threads(THREADS)?
        .with_inter_threads(1)?
        // Idle threads sleep instead of spinning between texts.
        .with_intra_op_spinning(false)?
        // Memory goes back to the system after each text.
        .with_execution_providers([CPUExecutionProvider::default()
            .with_arena_allocator(false)
            .build()])?
        .with_memory_pattern(false)?)
}

/// Writes the model again with its weights in a file next to it. The system
/// then reads the weights from disk as needed. Loaded from a single file, they
/// are copied several times and take over 800 MB more memory.
pub(crate) fn split_weights(single_file: &Path, model: &Path) -> Result<()> {
    let weights = model.with_extension("weights");
    let weights = weights
        .file_name()
        .and_then(|name| name.to_str())
        .context("the model's file name is not text")?;
    session_builder()?
        .with_optimization_level(GraphOptimizationLevel::Disable)?
        .with_config_entry(
            "session.optimized_model_external_initializers_file_name",
            weights,
        )?
        .with_config_entry(
            "session.optimized_model_external_initializers_min_size_in_bytes",
            "1024",
        )?
        .with_optimized_model_path(model)?
        .commit_from_file(single_file)
        .context("could not prepare the search model")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cosine(a: &MeaningVector, b: &[f32]) -> f32 {
        let a = a.0.iter().map(|&byte| f32::from(byte as i8));
        let dot: f32 = a.clone().zip(b).map(|(x, y)| x * y).sum();
        let length = |sum: f32| sum.sqrt();
        dot / length(a.map(|x| x * x).sum()) / length(b.iter().map(|y| y * y).sum())
    }

    fn rows(file: &str) -> Vec<Vec<&str>> {
        file.lines()
            .filter(|line| !line.starts_with('#'))
            .map(|line| line.split('\t').collect())
            .collect()
    }

    /// Needs the downloaded files, so it runs on request:
    /// `MISA_SEARCH_MODEL_DIR=<folder with downloaded.onnx and tokenizer.json>`.
    #[test]
    #[ignore = "needs the downloaded search model"]
    fn finds_the_right_moments_and_agrees_with_reference_vectors() {
        let source = std::env::var("MISA_SEARCH_MODEL_DIR").unwrap();
        let source = Path::new(&source);
        let dir = tempfile::tempdir().unwrap();
        let files = ModelFiles::in_dir(dir.path());
        std::fs::create_dir_all(files.model().parent().unwrap()).unwrap();
        std::fs::copy(source.join("tokenizer.json"), files.tokenizer()).unwrap();
        split_weights(&source.join("downloaded.onnx"), &files.model()).unwrap();
        let mut model = MeaningModel::load(&files).unwrap();

        let references = rows(include_str!("../tests/data/reference_vectors.tsv"));
        assert_eq!(references.len(), 6);
        for row in &references {
            let expected: Vec<f32> = row[1].split(' ').map(|n| n.parse().unwrap()).collect();
            let agreement = cosine(&model.embed(row[0]).unwrap(), &expected);
            assert!(agreement > 0.99, "{agreement} for {}", row[0]);
        }

        let moments: Vec<_> = rows(include_str!("../tests/data/moments.tsv"))
            .into_iter()
            .map(|row| (row[0], model.embed(row[3]).unwrap()))
            .collect();
        let mut found = std::collections::BTreeMap::new();
        for row in rows(include_str!("../tests/data/questions.tsv")) {
            let question = model.embed(row[2]).unwrap();
            let question: Vec<f32> = question.0.iter().map(|&b| f32::from(b as i8)).collect();
            let mut ranked: Vec<_> = moments
                .iter()
                .map(|(id, vector)| (cosine(vector, &question), *id))
                .collect();
            ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
            let hit = ranked[..10].iter().any(|(_, id)| *id == row[3]);
            *found.entry(row[0]).or_insert(0) += usize::from(hit);
        }
        println!("right moment in the first 10: {found:?}");
        assert!(found["held"] >= 18, "{found:?}");
        assert_eq!(found["exact"], 10, "{found:?}");
    }
}
