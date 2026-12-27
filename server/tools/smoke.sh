#!/usr/bin/env bash
# Starts the production image as Fly does and asks it a few questions. CI runs it on every change.
#   server/tools/smoke.sh <image> <database url>
set -euo pipefail
image="$1" database="$2"
# Without Supabase, recordings are kept in the working folder.
settings=(--network host -w /tmp -e DATABASE_URL="$database" -e PORT=8017
  -e AUTH_ISSUER=https://example.supabase.co/auth/v1 -e SUPABASE_SECRET_KEY=ci-placeholder)

say() { printf '%-46s %s\n' "$1" "$2"; }
fail() { echo "FAIL $1" >&2; docker logs smoke >&2 || true; exit 1; }
status() { curl -s -o /dev/null -w '%{http_code}' "http://localhost:8017$1"; }

docker run --rm "${settings[@]}" "$image" slovar release
docker run --rm "${settings[@]}" "$image" slovar release >/dev/null || fail "a second release changes nothing"
trap 'docker rm -f smoke >/dev/null' EXIT
start=$(date +%s%N)
docker run -d --name smoke --memory 256m "${settings[@]}" "$image" >/dev/null
for _ in $(seq 100); do [[ "$(status /api/health/ready)" == 200 ]] && break; sleep 0.05; done
[[ "$(status /api/health/ready)" == 200 ]] || fail "not ready after 5 s"
say "container start to ready" "$((($(date +%s%N) - start) / 1000000)) ms"

[[ "$(docker exec smoke id -u)" != 0 ]] || fail "runs as root"
curl -s http://localhost:8017/ | grep -q '<div id="root">' || fail "the web app isn't served"
[[ "$(status /api/me)" == 401 ]] || fail "/api/me without a login: $(status /api/me)"
docker exec smoke ffmpeg -hide_banner -loglevel error -f lavfi -i "sine=duration=1" -f wav - | wc -c |
  { read -r n; [[ "$n" -gt 10000 ]]; } || fail "ffmpeg makes no sound"
say "yt-dlp" "$(docker exec smoke yt-dlp --version)"
say "memory after these" "$(docker stats --no-stream --format '{{.MemUsage}}' smoke)"
say "image" "$(docker image inspect -f '{{.Size}}' "$image" | awk '{printf "%d MB", $1 / 1e6}')"
docker stop -t 10 smoke >/dev/null
[[ "$(docker inspect -f '{{.State.ExitCode}}' smoke)" == 0 ]] || fail "did not stop cleanly"
echo "The image works."
