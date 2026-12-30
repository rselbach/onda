#!/usr/bin/env bash
# Deploys the download page in site/ to https://rselbach.com/onda/ on the
# rselbach exe.dev VM: syncs the files, installs the nginx snippet, reloads
# nginx when its configuration tests clean, and checks the live page.
set -euo pipefail

readonly HOST="rselbach.exe.xyz"
readonly WEB_DIR="/var/www/onda"
readonly SNIPPET="/etc/nginx/snippets/onda.conf"
readonly SERVER_CONF="/etc/nginx/sites-enabled/default"
readonly URL="https://rselbach.com/onda/"

die() {
  echo "deploy-site: $*" >&2
  exit 1
}

# runs on the VM: installs the snippet uploaded to $1, includes it in the
# rselbach.com server block once, and rolls both files back if nginx rejects
# the result
configure_nginx() {
  local upload="$1"
  # shellcheck disable=SC2087 # expand the constants locally on purpose
  ssh "${HOST}" bash -s <<REMOTE
set -euo pipefail
server_conf="\$(readlink -f "${SERVER_CONF}")"
backup="\$(mktemp -d)"
committed=0
restore() {
  sudo cp -p "\${backup}/server.conf" "\${server_conf}"
  if [[ -f "\${backup}/snippet.conf" ]]; then
    sudo cp -p "\${backup}/snippet.conf" "${SNIPPET}"
  else
    sudo rm -f "${SNIPPET}"
  fi
}
cleanup() {
  if (( committed == 0 )) && [[ -f "\${backup}/server.conf" ]]; then
    restore || true
  fi
  sudo rm -rf "\${backup}" "${upload}"
}
trap cleanup EXIT
sudo cp -p "\${server_conf}" "\${backup}/server.conf"
if [[ -f "${SNIPPET}" ]]; then
  sudo cp -p "${SNIPPET}" "\${backup}/snippet.conf"
fi

sudo install -m 644 "${upload}/site-nginx.conf" "${SNIPPET}"
if ! grep -qF "include ${SNIPPET};" "\${server_conf}"; then
  if (( \$(grep -c '^ *server_name rselbach.com;' "\${server_conf}") != 1 )); then
    echo "expected one 'server_name rselbach.com;' in \${server_conf}" >&2
    exit 1
  fi
  sudo sed -i '/^ *server_name rselbach.com;/a\\    include ${SNIPPET};' \\
    "\${server_conf}"
fi

if ! sudo nginx -t 2>"\${backup}/nginx-t.log"; then
  cat "\${backup}/nginx-t.log" >&2
  echo "nginx rejected the configuration; restored the previous files" >&2
  exit 1
fi
if ! sudo systemctl reload nginx; then
  echo "nginx did not reload; restored the previous files" >&2
  exit 1
fi
committed=1
REMOTE
}

# fails unless the live page, its redirect, its script, and the blog respond
verify() {
  local headers
  headers="$(curl -fsSI "${URL}")" || die "${URL} did not return 2xx"
  grep -qi '^content-security-policy:.*connect-src https://rselbach.github.io' \
    <<<"${headers}" || die "${URL} is missing the expected CSP"

  local location
  location="$(curl -sS -o /dev/null -w '%{redirect_url}' "${URL%/}")"
  [[ "${location}" == "${URL}" ]] || die "${URL%/} redirects to '${location}'"

  local file
  for file in onda.css onda.js demo.js wave.png screenshot.webp icon.png; do
    curl -fsS -o /dev/null "${URL}${file}" || die "${URL}${file} failed"
  done
  curl -fsS -o /dev/null "https://rselbach.com/" || die "the blog root failed"
  echo "deployed ${URL}"
}

main() {
  local repo
  repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
  [[ -f "${repo}/site/index.html" ]] || die "site/index.html not found"

  # shellcheck disable=SC2029 # WEB_DIR is a local constant
  ssh "${HOST}" "sudo install -d -o exedev -g www-data -m 755 '${WEB_DIR}'"
  rsync -rlt --delete --delay-updates --chmod=Du=rwx,Dg=rx,Do=rx,Fu=rw,Fg=r,Fo=r \
    "${repo}/site/" "${HOST}:${WEB_DIR}/"
  # shellcheck disable=SC2029 # WEB_DIR is a local constant
  ssh "${HOST}" "chmod -R u=rwX,go=rX '${WEB_DIR}'"
  # a private folder, not a fixed /tmp name another user could claim
  local upload
  upload="$(ssh "${HOST}" mktemp -d)"
  if [[ ! "${upload}" =~ ^/tmp/tmp\.[A-Za-z0-9]+$ ]]; then
    die "unexpected remote temp dir: '${upload}'"
  fi
  if ! scp -q "${repo}/scripts/site-nginx.conf" "${HOST}:${upload}/site-nginx.conf"; then
    # shellcheck disable=SC2029 # upload was validated as a /tmp/tmp.* directory
    ssh "${HOST}" "rm -rf '${upload}'" || true
    die "failed to upload nginx configuration"
  fi
  configure_nginx "${upload}"
  verify
}

main "$@"
