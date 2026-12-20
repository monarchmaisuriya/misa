//! The speaker models ship inside the binary (`models/` at the repo root,
//! embedded with `include_bytes!`), so nothing is downloaded. ONNX Runtime
//! loads a model from a file, so each model is written once to the cache
//! folder and loaded from there.

use anyhow::{anyhow, Result};
use std::path::Path;
use std::path::PathBuf;
use tokio::sync::Mutex;
use tracing::warn;

use crate::speaker::create_session;

const MAX_RECOVERY_RETRIES: u8 = 1;

/// pyannote segmentation-3.0 (MIT licence).
const SEGMENTATION_MODEL: &[u8] = include_bytes!("../../../../models/segmentation-3.0.onnx");
/// WeSpeaker CAM++ trained on VoxCeleb. Its model card says Apache-2.0; the
/// project notes say VoxCeleb models follow CC BY 4.0. See THIRD_PARTY_LICENSES.md.
const EMBEDDING_MODEL: &[u8] = include_bytes!("../../../../models/wespeaker_en_voxceleb_CAM++.onnx");

/// Serialises writes of the model files, so two loads never write the same
/// file at once.
static MODEL_FILE_WRITE: Mutex<()> = Mutex::const_new(());

#[derive(Debug)]
pub struct LoadedModel {
    pub path: PathBuf,
    pub session: ort::session::Session,
}

#[derive(Clone, Copy)]
pub enum PyannoteModel {
    Segmentation,
    Embedding,
}

/// Load a speaker model from the copy embedded in the binary.
pub async fn load_model(model_type: PyannoteModel) -> Result<LoadedModel> {
    load_model_in(model_type, &get_cache_dir()?).await
}

async fn load_model_in(model_type: PyannoteModel, dir: &Path) -> Result<LoadedModel> {
    let mut retry_count = 0;
    loop {
        let path = write_model_file(model_type, dir).await?;
        match create_session(&path) {
            Ok(session) => return Ok(LoadedModel { path, session }),
            Err(err) if is_ort_load_error(&err) && retry_count < MAX_RECOVERY_RETRIES => {
                retry_count += 1;
                warn!(
                    "{:?} has ORT load error, rewriting it and retrying ({}/{}): {}",
                    path, retry_count, MAX_RECOVERY_RETRIES, err
                );
                let _ = tokio::fs::remove_file(&path).await;
            }
            Err(err) => return Err(err),
        }
    }
}

fn model_bytes(model_type: PyannoteModel) -> (&'static str, &'static [u8]) {
    match model_type {
        PyannoteModel::Segmentation => ("segmentation-3.0.onnx", SEGMENTATION_MODEL),
        PyannoteModel::Embedding => ("wespeaker_en_voxceleb_CAM++.onnx", EMBEDDING_MODEL),
    }
}

/// Write the embedded model to `dir` unless an identical file is already there.
async fn write_model_file(model_type: PyannoteModel, dir: &Path) -> Result<PathBuf> {
    let (filename, bytes) = model_bytes(model_type);
    let path = dir.join(filename);
    let _guard = MODEL_FILE_WRITE.lock().await;
    if tokio::fs::read(&path).await.ok().as_deref() == Some(bytes) {
        return Ok(path);
    }
    tokio::fs::create_dir_all(dir).await?;
    let partial = dir.join(format!("{filename}.partial"));
    tokio::fs::write(&partial, bytes).await?;
    tokio::fs::rename(&partial, &path).await?;
    Ok(path)
}

pub fn is_ort_load_error(err: &anyhow::Error) -> bool {
    for source in err.chain() {
        if source.downcast_ref::<ort::Error>().is_some() {
            return true;
        }
    }
    false
}

fn get_cache_dir() -> Result<PathBuf> {
    let proj_dirs = dirs::cache_dir().ok_or_else(|| anyhow!("failed to get cache dir"))?;
    Ok(proj_dirs.join("misa").join("models"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn speaker_models_load_from_the_binary_without_network() {
        let dir = tempdir().unwrap();
        for model_type in [PyannoteModel::Segmentation, PyannoteModel::Embedding] {
            let model = load_model_in(model_type, dir.path()).await.unwrap();
            let (_, bytes) = model_bytes(model_type);
            assert_eq!(std::fs::read(&model.path).unwrap(), bytes);
        }
    }

    #[tokio::test]
    async fn a_damaged_model_file_is_replaced_by_the_embedded_copy() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("segmentation-3.0.onnx");
        std::fs::write(&path, b"fake model").unwrap();

        let written = write_model_file(PyannoteModel::Segmentation, dir.path())
            .await
            .unwrap();

        assert_eq!(written, path);
        assert_eq!(std::fs::read(&path).unwrap(), SEGMENTATION_MODEL);
    }

    #[test]
    fn embedded_models_are_the_real_files_not_lfs_pointers() {
        // pyannote segmentation-3.0 is 5,983,836 bytes; WeSpeaker CAM++ is
        // 29,292,684 bytes. A git LFS pointer is about 130 bytes.
        assert_eq!(SEGMENTATION_MODEL.len(), 5_983_836);
        assert_eq!(EMBEDDING_MODEL.len(), 29_292_684);
    }

    #[test]
    fn non_ort_errors_are_not_classified_as_ort_errors() {
        assert!(!is_ort_load_error(&anyhow!("some unrelated error")));
    }
}
