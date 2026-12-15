"""Download ATC fine-tuned Whisper models from Hugging Face, merge LoRA adapters,
and convert each to a whisper.cpp GGML file in the HowCopyATC models folder.

Setup (in a folder of your choice, passed as CONVERT_DIR):
    python -m venv venv && venv\\Scripts\\pip install torch transformers peft safetensors huggingface_hub numpy
    curl -o src/convert-h5-to-ggml.py https://raw.githubusercontent.com/ggml-org/whisper.cpp/master/models/convert-h5-to-ggml.py
    curl -o whisper/whisper/assets/mel_filters.npz https://raw.githubusercontent.com/openai/whisper/main/whisper/assets/mel_filters.npz
Run:
    set CONVERT_DIR=<that folder> && venv\\Scripts\\python tools/convert_models.py [output names...]

Pre-converted jacktol models: https://huggingface.co/borisdiakur/whisper-finetuned-for-ATC-ggml
Stock models: https://huggingface.co/ggerganov/whisper.cpp
"""
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(os.environ.get("CONVERT_DIR", Path(__file__).parent))
CONVERTER = HERE / "src" / "convert-h5-to-ggml.py"
WHISPER_REPO = HERE / "whisper"
WORK = HERE / "hf"
MODELS = Path(os.environ["USERPROFILE"]) / "Documents" / "HowCopyATC" / "models"

# (output name, repo id, LoRA base repo or None)
JOBS = [
    ("ggml-atc-turbo-us-v3.bin", "thomaseibner/whisper-large-v3-turbo-us-atc-v3", "openai/whisper-large-v3-turbo"),
    ("ggml-atc-turbo-us-v2.bin", "thomaseibner/whisper-large-v3-turbo-us-atc-v2", "openai/whisper-large-v3-turbo"),
    ("ggml-atc-turbo-atcosim.bin", "tclin/whisper-large-v3-turbo-atcosim-finetune", None),
    ("ggml-atc-small.en-atco2.bin", "jlvdoorn/whisper-small.en-atco2-asr", None),
]
ONLY = set(sys.argv[1:])


def log(*a):
    print(*a, flush=True)


def snapshot(repo):
    from huggingface_hub import snapshot_download

    return Path(snapshot_download(repo, local_dir=WORK / repo.replace("/", "__"),
                                  allow_patterns=["*.json", "*.txt", "*.safetensors"]))


def merge(adapter_dir, base_repo, out_dir):
    import torch
    from peft import PeftModel
    from transformers import WhisperForConditionalGeneration

    base_dir = snapshot(base_repo)
    model = WhisperForConditionalGeneration.from_pretrained(base_dir, torch_dtype=torch.float32)
    model = PeftModel.from_pretrained(model, adapter_dir).merge_and_unload()
    model.save_pretrained(out_dir, safe_serialization=True)
    # The converter needs the base model's tokenizer files next to the weights.
    for f in base_dir.iterdir():
        if f.suffix in (".json", ".txt") and not (out_dir / f.name).exists():
            shutil.copy(f, out_dir / f.name)
    return out_dir


def convert(model_dir, out_name):
    if not (model_dir / "added_tokens.json").exists():
        (model_dir / "added_tokens.json").write_text("{}", encoding="utf-8")
    if not (model_dir / "vocab.json").exists():
        sys.exit(f"{model_dir}: no vocab.json, cannot convert")
    tmp = WORK / ("out_" + out_name)
    tmp.mkdir(parents=True, exist_ok=True)
    r = subprocess.run([sys.executable, str(CONVERTER), str(model_dir), str(WHISPER_REPO), str(tmp)],
                       stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
    if r.returncode != 0:
        log(r.stderr[-2000:])
        raise SystemExit(f"conversion failed for {out_name}")
    shutil.move(str(tmp / "ggml-model.bin"), str(MODELS / out_name))
    log(f"  -> {MODELS / out_name} ({(MODELS / out_name).stat().st_size / 1e6:.0f} MB)")


for out_name, repo, base in JOBS:
    if ONLY and out_name not in ONLY:
        continue
    if (MODELS / out_name).exists():
        log(f"skip {out_name}: exists")
        continue
    log(f"== {out_name} from {repo}")
    try:
        d = snapshot(repo)
        if base:
            d = merge(d, base, WORK / (repo.replace("/", "__") + "__merged"))
        convert(d, out_name)
    except BaseException as e:  # keep going with the other models
        log(f"  FAILED: {e!r}")
log("all done")
