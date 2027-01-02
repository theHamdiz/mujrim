#!/usr/bin/env bash
# Joins the guides into docs/llms-full.txt, for programs that want to read all of them at once, and
# puts the scripts that install Mujrim on the website. A test fails when any of it is out of date.
set -euo pipefail
cd "$(dirname "$0")/../docs"

guides="$(sed -n 's/^guides: \[\(.*\)\]$/\1/p' _config.yml | tr -d ',')"
{
  printf '# Mujrim: all guides\n'
  for guide in $guides; do
    printf '\n<!-- https://mujrim.cc/%s.html -->\n\n' "${guide%.md}"
    cat "$guide"
  done
} >llms-full.txt

cp ../install.sh ../install.ps1 .
