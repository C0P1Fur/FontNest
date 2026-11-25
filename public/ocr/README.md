# OCR 资源

FontNest 使用 PaddlePaddle 发布的 [PP-OCRv5 Mobile REC ONNX](https://huggingface.co/PaddlePaddle/PP-OCRv5_mobile_rec_onnx/tree/ed152b8b495f84de93cda5709d768548a9127622)，授权为 Apache 2.0，随附 `LICENSE-paddleocr.txt`。

- `ppocrv5-mobile-rec.onnx` 是上游未修改的 `inference.onnx`。SHA‑256 为 `da72dc72ca4dc220df0dfde68c1dedc31c58d3e76a25871122e5056227d50092`。
- `ppocrv5-mobile-rec.dict.json` 按原顺序提取了该提交 `inference.yml` 的 `PostProcess.character_dict`，共 18,383 项。CTC 类别 0 为空白，最后一类为 ASCII 空格。JSON 以 LF 结尾时 SHA‑256 为 `8ad94e456475f65c95944b1b1601695b3f027198163bdd31b1bb31092e185642`。
- ONNX Runtime Web 由 `pnpm-lock.yaml` 锁定，WASM 及其 JavaScript 加载器在构建时随应用打包。版权属于 Microsoft Corporation，授权为 MIT。 [许可证](https://github.com/microsoft/onnxruntime/blob/main/LICENSE) · [第三方声明](https://github.com/microsoft/onnxruntime/blob/main/ThirdPartyNotices.txt)
