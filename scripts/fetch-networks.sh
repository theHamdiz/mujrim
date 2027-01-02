#!/usr/bin/env bash
# Downloads the networks that engines and tests embed and git does not track.
# Files that are present and undamaged are kept; a stopped download continues.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../networks"

sum() {
  if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

while read -r name hash url; do
  if [[ -f "$name" && "$(sum "$name")" == "$hash" ]]; then
    continue
  fi
  echo "fetching $name"
  curl -fsSL --retry 5 --retry-delay 2 -C - -o "$name.part" "$url"
  if [[ "$(sum "$name.part")" != "$hash" ]]; then
    rm -f "$name.part"
    echo "$name does not have the expected content" >&2
    exit 1
  fi
  mv "$name.part" "$name"
done <<'LIST'
reckless_v60.nnue 7f587dfb1fe5d74d53909328afa6fd51650c8c7f45907602db7fbb1e52948c61 https://github.com/codedeliveryservice/RecklessNetworks/releases/download/networks/v60-7f587dfb.nnue
nn-1a298aa575a0.nnue 1a298aa575a085434d29027978dc36867fe9c5bcea9376654b7a8eba1e52dfc2 https://tests.stockfishchess.org/api/nn/nn-1a298aa575a0.nnue
viri_default.nnue.zst 066c172e22c25ee3d3b4084ad44ff761426f906a9c536cabd0127d17413d0585 https://github.com/cosmobobak/viridithas-networks/releases/download/v109/sandhi-s2-b200.nnue.zst
net87perm.bin 26cc34cc2f8df06d2c0c0cc0c2fade6cd354326c5c73e363fa6284d3e3362b16 https://github.com/gab8192/Obsidian-nets/releases/download/nets/net87perm.bin
0178r.bin 663e0531ac71c6c7c6d3bc4f1fac923bf69136f9786fa1da5c4ac25382aee54b https://github.com/Yoshie2000/PlentyNetworks/releases/download/0178r/0178r.bin
LIST
