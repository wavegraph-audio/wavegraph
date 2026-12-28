#!/usr/bin/env bash
set -euo pipefail

repo=${GITHUB_REPOSITORY:-wavegraph-audio/wavegraph}
tag=$(gh api --paginate "repos/$repo/releases?per_page=100" \
  --jq '.[] | select(.draft == false and .prerelease == false) | .tag_name
    | select(test("^wavegraph-fm1/v[0-9]+\\.[0-9]+\\.[0-9]+(\\+[A-Za-z0-9.-]+)?$"))' |
  LC_ALL=C sort -V | tail -n 1)
if [[ -z "$tag" ]]; then
  echo "No stable wavegraph-fm1 release found in $repo" >&2
  exit 1
fi

version=${tag#wavegraph-fm1/v}
image="wavegraph-fm1-$version.bin"
dir=emulator/firmware
mkdir -p "$dir"
stage=$(mktemp -d "$dir/.download.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT

gh release download "$tag" --repo "$repo" --pattern "$image" --dir "$stage"
source_commit=$(gh api "repos/$repo/commits/$tag" --jq '.sha')
provenance=(--repo "$repo")
if [[ "$tag" == wavegraph-fm1/v0.1.7 ]]; then
  # The last image built before the repository transfer has the original source identity.
  provenance=(--repo fm1-rust/wavegraph --bundle .github/attestations/wavegraph-fm1-0.1.7.sigstore.json)
fi

# Pin the annotated fm1-build tag object used by each release workflow.
case "$version" in
  0.1.[1-8]|0.2.0) signer_digest=5ba8c359b1744cc53c4530b15eff52d0d5c1255b ;; # v1
  *) signer_digest=6caadfebef82a25185b370e3fbc8680e6e2d658d ;; # v2
esac
gh attestation verify "$stage/$image" "${provenance[@]}" \
  --source-ref "refs/tags/$tag" --source-digest "$source_commit" \
  --signer-workflow zvenson/fm1-build/.github/workflows/build.yml \
  --signer-digest "$signer_digest"

jq -n --arg label "Firmware v$version" --arg image "$image" \
  --arg url "https://github.com/$repo/releases/tag/$tag" \
  '{label: $label, image: $image, url: $url}' > "$stage/current.json"
mv "$stage/$image" "$dir/$image"
mv "$stage/current.json" "$dir/current.json"
