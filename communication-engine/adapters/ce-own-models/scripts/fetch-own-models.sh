#!/usr/bin/env bash
# Fetch Talktual's own models for testing (lean launch L1/L2, decision D-26:
# nothing here goes to production before L3 and the owner's test).
#
#   * translation: Helsinki-NLP OPUS-MT, English <-> Hungarian and German
#     (Apache-2.0), from huggingface.co at pinned revisions;
#   * voices: current rhasspy/piper-voices builds (pinned revision), whose
#     model cards were read for the licence audit
#     (docs/platform/14-model-audit.md section 5.1). Not the sherpa-onnx
#     repacks: those are older builds of some of the same voices.
#
# Every file is pinned by revision and sha256 (recorded 2027-01-02); a
# mismatch aborts and nothing half-downloaded is kept. Files already present
# with the right checksum are not downloaded again. Writes the catalogue
# own-models.json. The voices then need preparing once for sherpa-onnx:
#   talktual-bridge --own-models DEST --prepare-own-models
#
# Usage: scripts/fetch-own-models.sh [dest]   (default: ~/own-models)
set -euo pipefail
command -v sha256sum >/dev/null || sha256sum() { shasum -a 256 "$@"; }   # macOS
dest="${1:-$HOME/own-models}"
hf=https://huggingface.co
piper="$hf/rhasspy/piper-voices/resolve/8d2c956a41f53fda9e69322732b123196795ab29"
en_hu="$hf/Helsinki-NLP/opus-mt-en-hu/resolve/3348ada1a7a4f2c5a6897de398111c28d6ba2ac4"
hu_en="$hf/Helsinki-NLP/opus-mt-hu-en/resolve/5100503fae5f3edaae9a1f6b57f27ae46ddd23d5"
en_de="$hf/Helsinki-NLP/opus-mt-en-de/resolve/97e57f7601365a5441810dd393dcfec217fad693"
de_en="$hf/Helsinki-NLP/opus-mt-de-en/resolve/8df805fe209097a91f54aeb96721e05a4042658f"

ok() { echo "$1  $2" | sha256sum -c --status - 2>/dev/null; }

# sha256, path under dest, source URL
while read -r sum rel url; do
  [[ -z "$sum" ]] && continue
  out="$dest/$rel"
  ok "$sum" "$out" && continue
  mkdir -p "$(dirname "$out")"
  curl -fsSL --retry 3 -o "$out.partial" "$url"
  if ! ok "$sum" "$out.partial"; then
    rm -f "$out.partial"
    echo "checksum mismatch, nothing kept: $url" >&2
    exit 1
  fi
  mv "$out.partial" "$out"
  echo "fetched $rel"
done <<EOF
9ad007e04e04dfd157696ea883c895e59131a069859316d1d9cea1073c1a8d0c mt/opus-mt-en-hu/config.json $en_hu/config.json
13cc9fb7021c19589da645e49efe801ac51e9563db22da262156903ddb98cea6 mt/opus-mt-en-hu/source.spm $en_hu/source.spm
e53f2bee88be1541f17929195532b2c77e5bbd6dfb69aeb0589d8fe457a2b6b0 mt/opus-mt-en-hu/target.spm $en_hu/target.spm
b781384d9efa8501f919909e6bf9d23138b874503ca9e795b30ec567767e4b92 mt/opus-mt-en-hu/vocab.json $en_hu/vocab.json
70abf76642afbf4280e89ccf74a494cd811f8b42906ad000df7390e31ab11fc0 mt/opus-mt-en-hu/pytorch_model.bin $en_hu/pytorch_model.bin
96b389ef5fae2b4965a85e4e25dedeb11b31b436a9c4566a865083d1fae4c3e9 mt/opus-mt-en-hu/README.md $en_hu/README.md
e86094e8d8ff7ffe31b01465c6f4b37ea342046858be7521bc0ceb390045d6ac mt/opus-mt-hu-en/config.json $hu_en/config.json
e53f2bee88be1541f17929195532b2c77e5bbd6dfb69aeb0589d8fe457a2b6b0 mt/opus-mt-hu-en/source.spm $hu_en/source.spm
13cc9fb7021c19589da645e49efe801ac51e9563db22da262156903ddb98cea6 mt/opus-mt-hu-en/target.spm $hu_en/target.spm
b781384d9efa8501f919909e6bf9d23138b874503ca9e795b30ec567767e4b92 mt/opus-mt-hu-en/vocab.json $hu_en/vocab.json
4bab7fefab6114362456b0e217131b9de7f463173ea4564b71626ae0f30d7d46 mt/opus-mt-hu-en/pytorch_model.bin $hu_en/pytorch_model.bin
50c49a8d5b92bd553cbe291ca6294e05dddc76e0175f5c6dd0269bc4563faee7 mt/opus-mt-hu-en/README.md $hu_en/README.md
41c7890e6f6c1f72c5c626569cfe739a8362080940edbb1747f25173f541653b mt/opus-mt-en-de/config.json $en_de/config.json
678f2a1177d8389f67b66299762dcc4fc567e89b07e212ba91b0c56daecf47ce mt/opus-mt-en-de/source.spm $en_de/source.spm
bbd1f495eea99c8e21ae086d9146e0fa7b096c3dfdd9ba07ab8b631889df5c9b mt/opus-mt-en-de/target.spm $en_de/target.spm
0d70d89fee4a8b4ef99a56d712163baadcabd5600a597f71515547ee70306329 mt/opus-mt-en-de/vocab.json $en_de/vocab.json
da068344b1b0c20e6d4a8f77f48e06646b90d679029006b18579e68977206bdd mt/opus-mt-en-de/pytorch_model.bin $en_de/pytorch_model.bin
00d7395268621c07a39ac37154dabf6fcb01415d87c8c82f655b820bd72d0553 mt/opus-mt-en-de/README.md $en_de/README.md
89368ef76ea89581025cdf605caac75b8a22af2c1a90ec57c8a5001f10537eeb mt/opus-mt-de-en/config.json $de_en/config.json
bbd1f495eea99c8e21ae086d9146e0fa7b096c3dfdd9ba07ab8b631889df5c9b mt/opus-mt-de-en/source.spm $de_en/source.spm
678f2a1177d8389f67b66299762dcc4fc567e89b07e212ba91b0c56daecf47ce mt/opus-mt-de-en/target.spm $de_en/target.spm
0d70d89fee4a8b4ef99a56d712163baadcabd5600a597f71515547ee70306329 mt/opus-mt-de-en/vocab.json $de_en/vocab.json
e743c3070f61f477cb62fe95ef2c9be2e77f3e488cb6b8030ff8a19e8295c87d mt/opus-mt-de-en/pytorch_model.bin $de_en/pytorch_model.bin
05c6de556dbc088f6b3c593a9b1d9264332ebdcd1a15c9f00f3b7b3355653345 mt/opus-mt-de-en/README.md $de_en/README.md
134086669d0c0565672a4d9db812d8a8578d8dfc8f675a3f730456cf535bd1f2 voice/hu_HU-anna-medium/hu_HU-anna-medium.onnx $piper/hu/hu_HU/anna/medium/hu_HU-anna-medium.onnx
29471452aad97f5d6143c2fe346bf205cb0e42acdb7b6595413695d792efe5e5 voice/hu_HU-anna-medium/hu_HU-anna-medium.onnx.json $piper/hu/hu_HU/anna/medium/hu_HU-anna-medium.onnx.json
c72c488c237fbcf0c931cd6011da3ea55f3ced967811ba4d9e905a9b91a428af voice/hu_HU-anna-medium/MODEL_CARD $piper/hu/hu_HU/anna/medium/MODEL_CARD
fd270eb3d1ebf91d763f8a0f949b1b1bebdfefaea18c3aaf8577dd34536e064f voice/de_DE-thorsten-medium/de_DE-thorsten-medium.onnx $piper/de/de_DE/thorsten/medium/de_DE-thorsten-medium.onnx
e5bb7410dcbbcc0be6f4544f6bc66612b315ab5cb3099ec44bb46d860bc7cca9 voice/de_DE-thorsten-medium/de_DE-thorsten-medium.onnx.json $piper/de/de_DE/thorsten/medium/de_DE-thorsten-medium.onnx.json
c638118fb06eb07d59e60270097c250cf2de81a037320a8a6306fec652ad13b0 voice/de_DE-thorsten-medium/MODEL_CARD $piper/de/de_DE/thorsten/medium/MODEL_CARD
abf4b998e34045cbd00eaf050de2de620f81ded6eb8b85a24b022a1c2b3f08d2 voice/en_US-joe-medium/en_US-joe-medium.onnx $piper/en/en_US/joe/medium/en_US-joe-medium.onnx
9b91a652090ffa8a49e36569afa9acc8ead2b3a22a950e8e6ca11914f3e85d56 voice/en_US-joe-medium/en_US-joe-medium.onnx.json $piper/en/en_US/joe/medium/en_US-joe-medium.onnx.json
4b319248135916e8f5433ce7a9fe5271026b05cb598bab05807b22cb17fd129b voice/en_US-joe-medium/MODEL_CARD $piper/en/en_US/joe/medium/MODEL_CARD
2e0a55e140de672aa19b182602b407607bd2e6c35fc6020c0b1516053c02e995 voice/en_GB-cori-medium/en_GB-cori-medium.onnx $piper/en/en_GB/cori/medium/en_GB-cori-medium.onnx
7204f5ead17759278419129290e51ebb414f09f7ac6cd0e567532592956bbbac voice/en_GB-cori-medium/en_GB-cori-medium.onnx.json $piper/en/en_GB/cori/medium/en_GB-cori-medium.onnx.json
b1cdf93d1b0586941518677eb69c4ebd2db65573c57daeb7e45d3a658aae6cb8 voice/en_GB-cori-medium/MODEL_CARD $piper/en/en_GB/cori/medium/MODEL_CARD
EOF

# The catalogue. f0_hz: each voice's median speaking pitch (measured with
# the prepared voice, median of three sentences), used to pick the voice
# nearest the speaker's pitch.
cat > "$dest/own-models.json.partial" <<'JSON'
{
  "version": 1,
  "translation": [
    {"from": "en", "to": "hu", "path": "mt/opus-mt-en-hu", "licence": "Apache-2.0", "credit": "OPUS-MT en-hu, Helsinki-NLP (Tiedemann and Thottingal, 2020)"},
    {"from": "hu", "to": "en", "path": "mt/opus-mt-hu-en", "licence": "Apache-2.0", "credit": "OPUS-MT hu-en, Helsinki-NLP (Tiedemann and Thottingal, 2020)"},
    {"from": "en", "to": "de", "path": "mt/opus-mt-en-de", "licence": "Apache-2.0", "credit": "OPUS-MT en-de, Helsinki-NLP (Tiedemann and Thottingal, 2020)"},
    {"from": "de", "to": "en", "path": "mt/opus-mt-de-en", "licence": "Apache-2.0", "credit": "OPUS-MT de-en, Helsinki-NLP (Tiedemann and Thottingal, 2020)"}
  ],
  "voices": [
    {"lang": "hu", "id": "hu_HU-anna-medium", "path": "voice/hu_HU-anna-medium", "model": "hu_HU-anna-medium.onnx", "espeak": "hu", "f0_hz": 192,
     "licence": "CC0-1.0 AND CC-BY-4.0", "credit": "Piper voice hu_HU-anna-medium (dataset: OHF-Voice voice-datasets, CC0); base model hifi_tts_92 (Hi-Fi Multi-Speaker English TTS Dataset, NVIDIA Corporation, CC BY 4.0)"},
    {"lang": "de", "id": "de_DE-thorsten-medium", "path": "voice/de_DE-thorsten-medium", "model": "de_DE-thorsten-medium.onnx", "espeak": "de", "f0_hz": 114,
     "licence": "CC0-1.0", "credit": "Piper voice de_DE-thorsten-medium (Thorsten-Voice dataset by Thorsten Müller, CC0); base model rdh (CC0)"},
    {"lang": "en", "id": "en_US-joe-medium", "path": "voice/en_US-joe-medium", "model": "en_US-joe-medium.onnx", "espeak": "en-us", "f0_hz": 98,
     "licence": "CC0-1.0", "credit": "Piper voice en_US-joe-medium (dataset: OHF-Voice voice-datasets, CC0); base model rdh (CC0)"},
    {"lang": "en", "id": "en_GB-cori-medium", "path": "voice/en_GB-cori-medium", "model": "en_GB-cori-medium.onnx", "espeak": "en-gb-x-rp", "f0_hz": 199,
     "licence": "CC-BY-4.0", "credit": "Piper voice en_GB-cori-medium: the voice of Cori Samuel (LibriVox reader 92), Hi-Fi Multi-Speaker English TTS Dataset, NVIDIA Corporation, CC BY 4.0"}
  ]
}
JSON
mv "$dest/own-models.json.partial" "$dest/own-models.json"
echo "catalogue: $dest/own-models.json"
echo "next, once: talktual-bridge --own-models $dest --prepare-own-models"
