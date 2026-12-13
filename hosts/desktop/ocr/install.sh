#!/bin/sh
# Extract a pinned Ubuntu Noble amd64 runtime in a fresh, user-owned directory.
set -eu
dest=${1:?usage: sh install.sh NEW_DIRECTORY}
mkdir -- "$dest"
while read -r sha path; do
    deb="$dest/${path##*/}"
    curl --fail --silent --show-error --location "https://archive.ubuntu.com/ubuntu/pool/$path" -o "$deb"
    printf '%s  %s\n' "$sha" "$deb" | sha256sum -c -
    dpkg-deb -x "$deb" "$dest"
done <<'PACKAGES'
2dfac382d77215aee0c3de4a2a2205505d5f2195e72e79b54ad32154fc08da77 universe/t/tesseract/tesseract-ocr_5.3.4-1build5_amd64.deb
a38438115dc203b5abc1e6a6b24eb5273ba82161a11faa2f619bf5f7622efb14 universe/t/tesseract/libtesseract5_5.3.4-1build5_amd64.deb
b1996b3113c78663f4dd16cf18aa1f288b07e9624f8d4a0ddbd7d9b52a234ba7 universe/t/tesseract-lang/tesseract-ocr-eng_4.1.0-2_all.deb
c2bb81d58f032b09917c0d50994cce905287a1596304a4e99681a03601456ea8 universe/l/leptonlib/liblept5_1.82.0-3build4_amd64.deb
b4e618d2237da9b00b88947113ebad8f93134f07f670a2df59cc5201c6c4307f main/liba/libarchive/libarchive13t64_3.7.2-2ubuntu0.9_amd64.deb
8137945ac9167f26d0264f403ffb48a45974f096e8acab5479e33fdba6c28a36 main/g/giflib/libgif7_5.2.2-1ubuntu1.2_amd64.deb
494ae4b87ff5f79d1f52dd93b16c58774a50763e5b3f31cff4fe94f30f814462 main/o/openjpeg2/libopenjp2-7_2.5.0-2ubuntu0.6_amd64.deb
PACKAGES
