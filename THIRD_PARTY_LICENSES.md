# Third-party licences

misa is MIT-licensed (see `LICENSE`). Parts of it were copied from the projects below and then renamed and changed. This is the only file in the repository that names them. `scripts/check-names.sh` enforces that.

## screenpipe

- Source: https://github.com/screenpipe/screenpipe at commit `892199f74`, the last commit before its licence changed (2026-06-10). Its proprietary `ee/` folder was not copied, and nothing after that commit was copied.
- Copied: the folders listed under "Copied folders".

```
MIT License

Copyright (c) 2024-2026 louis030195

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Freefall

- Source: https://github.com/walidboulanouar/freefall at commit `67d375713`
- Used for: macOS permission checks, stable signing and the MCP setup patterns (later parts of the build).

```
MIT License

Copyright (c) 2026 Freefall contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Luci-skills

- Source: https://github.com/Memories-ai-labs/Luci-skills at commit `3a12461d3`
- Used for: the agent skill file layout (later parts of the build).

```
MIT License

Copyright (c) 2026 OpenInterX

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Copied folders

| misa folder | Copied from | Commit |
| --- | --- | --- |
| `crates/misa-a11y` | screenpipe `crates/screenpipe-a11y` | `892199f74` |
| `crates/misa-apple-intelligence` | screenpipe `crates/screenpipe-apple-intelligence` | `892199f74` |
| `crates/misa-audio` | screenpipe `crates/screenpipe-audio` | `892199f74` |
| `crates/misa-capture` | screenpipe `crates/screenpipe-capture` | `892199f74` |
| `crates/misa-config` | screenpipe `crates/screenpipe-config` | `892199f74` |
| `crates/misa-connect` | screenpipe `crates/screenpipe-connect` | `892199f74` |
| `crates/misa-core` | screenpipe `crates/screenpipe-core` | `892199f74` |
| `crates/misa-db` | screenpipe `crates/screenpipe-db` | `892199f74` |
| `crates/misa-engine` | screenpipe `crates/screenpipe-engine` | `892199f74` |
| `crates/misa-events` | screenpipe `crates/screenpipe-events` | `892199f74` |
| `crates/misa-redact` | screenpipe `crates/screenpipe-redact` | `892199f74` |
| `crates/misa-rfdetr-mlx` | screenpipe `crates/screenpipe-rfdetr-mlx` | `892199f74` |
| `crates/misa-screen` | screenpipe `crates/screenpipe-screen` | `892199f74` |
| `crates/misa-secrets` | screenpipe `crates/screenpipe-secrets` | `892199f74` |
| `crates/misa-sync` | screenpipe `crates/screenpipe-sync` | `892199f74` |
| `crates/misa-vault` | screenpipe `crates/screenpipe-vault` | `892199f74` |
| `Cargo.toml`, `Cargo.lock`, `.cargo/config.toml` | screenpipe repository root | `892199f74` |
| `vendor/cpal` | https://github.com/screenpipe/cpal | `c7a610aee5c6037c9c69dc5bf7f2a850da8d8b12` |
| `vendor/whisper-rs` (includes `sys/whisper.cpp`) | https://github.com/screenpipe/whisper-rs | `97e4070` |
| `vendor/rusty-tesseract` | https://github.com/screenpipe/rusty-tesseract | `08346c1de08d122c7121425abc79081c30dbf778` |
| `vendor/sck-rs` | https://github.com/screenpipe/sck-rs | `b7f48a1236b2339350baa1375a805c7ce32f88df` |

Left out on purpose: the `opf-rs` text redactor (licensed CC BY-NC 4.0, non-commercial only) and the `selah` test audio files (copyright unknown).

## Vendored libraries

### cpal (`vendor/cpal`)

Licensed under the Apache License, Version 2.0. The full text is in `vendor/cpal/LICENSE`. misa's copy changes the old project's file headers and names only.

### whisper-rs (`vendor/whisper-rs`)

Released into the public domain under the Unlicense. The full text is in `vendor/whisper-rs/LICENSE`.

### whisper.cpp (`vendor/whisper-rs/sys/whisper.cpp`)

- Source: https://github.com/ggerganov/whisper.cpp (submodule of whisper-rs)
- Full text also in `vendor/whisper-rs/sys/whisper.cpp/LICENSE`.

```
MIT License

Copyright (c) 2023-2024 The ggml authors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### rusty-tesseract (`vendor/rusty-tesseract`)

- Source: the fork listed under "Copied folders"
- Full text also in `vendor/rusty-tesseract/LICENSE`.

```
MIT License

Copyright (c) 2022 thomasgruebl

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### sck-rs (`vendor/sck-rs`)

Declared `license = "MIT"` in its `Cargo.toml`. The source publishes no LICENSE file and no copyright line, so the MIT permission notice above applies with no named holder.

## Linked into the misa binary

### ONNX Runtime 1.22.0

- Source: https://github.com/microsoft/onnxruntime (prebuilt static library, linked at build time)
- Not stored in this repository; the build links it.

```
MIT License

Copyright (c) Microsoft Corporation

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Models stored in this repository

Both files sit in `models/` and are embedded in the misa binary by `crates/misa-audio/src/speaker/models.rs`. Nothing is downloaded at run time.

### pyannote segmentation-3.0 (`models/segmentation-3.0.onnx`)

- Source: https://huggingface.co/pyannote/segmentation-3.0 (ONNX export)
- Licence: MIT. SHA-256 b78fc48113bb46fd247ae6a9aea737079550c647638db961df7e0e1e9f4ba62e.

### WeSpeaker CAM++, VoxCeleb (`models/wespeaker_en_voxceleb_CAM++.onnx`)

- Source: https://github.com/wenet-e2e/wespeaker (ONNX export of the VoxCeleb CAM++ model)
- Licence: the model card at https://huggingface.co/Wespeaker/wespeaker-voxceleb-campplus states Apache-2.0. The project's pretrained-model notes (https://github.com/wenet-e2e/wespeaker/blob/master/docs/pretrained.md, "Model License") state that models trained on VoxCeleb follow the dataset's Creative Commons Attribution 4.0 International licence. misa meets both: this entry is the attribution, and the file is unchanged.
- Training data: VoxCeleb (https://mm.kaist.ac.kr/datasets/voxceleb/), CC BY 4.0.
- SHA-256 c46fad10b5f81e1aa4a60c162714208577093655076c5450f8c469e522ec54ef.
