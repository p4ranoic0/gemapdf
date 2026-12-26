#!/usr/bin/env bash
# Uso: scripts/release.sh <versión> [--publish]
# Sin --publish sólo lee: consulta GitHub/crates.io y muestra las mutaciones.
# Los bloqueos de rama, árbol, sincronización, CI y tags se diagnostican como
# avisos en dry-run; --publish se detiene ante el primero. Una versión errónea,
# un changelog ausente o una consulta fallida siempre detienen el guion.
# El gate compila: en dry-run sólo se muestra y se mide pkg/ si ya existe
# (sin garantizar su vigencia). Con --publish se construye y verifica de nuevo.
# Requiere bash, git, gh autenticado, curl, python3, gzip, cargo y wasm-pack.
# Reanudar con la misma versión: nunca se sobrescriben tags ni se fuerza push.
# Orden de publicación: gema-jpx → gema-compress → gema-edit → gema-cli → gema-wasm.
set -euo pipefail

die() { printf 'ERROR: %s\n' "$*" >&2; exit 1; }
warn() { printf 'AVISO: %s\n' "$*" >&2; }
block() {
  if "$publish"; then die "$@"; fi
  warn "$* (bloquea --publish)."
  blockers=$((blockers + 1))
}
run() {
  printf '+'
  printf ' %q' "$@"
  printf '\n'
  if "$publish"; then "$@"; fi
}

[[ $# -ge 1 && $# -le 2 ]] || die 'Uso: scripts/release.sh <versión> [--publish]'
version=$1
publish=false
if [[ $# -eq 2 ]]; then
  [[ $2 == --publish ]] || die "Opción desconocida: $2"
  publish=true
fi
[[ $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z.-]+)?$ ]] || die 'Versión inválida (sin prefijo v).'
for tool in git gh curl python3 gzip awk wc; do
  command -v "$tool" >/dev/null 2>&1 || die "Falta la herramienta $tool."
done
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"
blockers=0
head=$(git rev-parse HEAD)
short_head=$(git rev-parse --short HEAD)
tag="v$version"
wasm_tag="wasm-v$version"
pkg="$root/crates/gema-wasm/pkg"
files=(gema_wasm_bg.wasm gema_wasm.js gema_wasm.d.ts gema_wasm_bg.wasm.d.ts package.json README.md LICENSE-APACHE LICENSE-MIT THIRD_PARTY_NOTICES.md compress edit)
if "$publish"; then
  printf 'Publicación de GemaPDF %s desde %s\n' "$version" "$head"
else
  printf 'Dry-run de GemaPDF %s desde %s (sin escrituras)\n' "$version" "$head"
fi

# ls-remote comprueba el remoto real sin fetch ni cambios en refs locales.
[[ -z $(git status --porcelain=v1 --untracked-files=all) ]] || block 'El árbol de trabajo no está limpio'
branch=$(git symbolic-ref --quiet --short HEAD || true)
[[ $branch == main ]] || block "La rama actual es ${branch:-HEAD separado}; se requiere main"
remote_refs=$(git ls-remote origin refs/heads/main refs/heads/npm \
  "refs/tags/$tag" "refs/tags/$tag^{}" "refs/tags/$wasm_tag" "refs/tags/$wasm_tag^{}")
remote_ref() { awk -v ref="$1" '$2 == ref { print $1 }' <<< "$remote_refs"; }
remote_main=$(remote_ref refs/heads/main)
[[ -n $remote_main ]] || die 'No existe origin/main en el remoto.'
[[ $head == "$remote_main" ]] || block "HEAD $head difiere de origin/main $remote_main"
ci=$(gh run list --branch main --commit "$head" --workflow ci.yml --event push \
  --limit 1 --json headSha,status,conclusion)
if ! python3 -c 'import json,sys
r=json.load(sys.stdin)
sys.exit(0 if r and r[0]["headSha"] == sys.argv[1] and
         r[0]["status"] == "completed" and r[0]["conclusion"] == "success" else 1)' "$head" <<< "$ci"; then
  block "No hay un CI de push a main completado con éxito para $head"
else
  printf 'CI del commit: verde.\n'
fi

workspace_version=$(awk '
  /^\[/ { section = ($0 ~ /^\[workspace\.package\][[:space:]]*$/) }
  section && /^[[:space:]]*version[[:space:]]*=/ { split($0, parts, "\""); print parts[2]; exit }
' Cargo.toml)
[[ $workspace_version == "$version" ]] || die "La versión del workspace es $workspace_version; se pidió $version."
awk -v v="$version" '$1 == "##" && $2 == v { found=1 } END { exit !found }' CHANGELOG.md ||
  die "Falta la sección ## $version en CHANGELOG.md."
printf 'Workspace y CHANGELOG: %s OK.\n' "$version"

run bash scripts/wasm-size-gate.sh
if [[ -f $pkg/gema_wasm_bg.wasm ]]; then
  raw=$(wc -c < "$pkg/gema_wasm_bg.wasm" | tr -d '[:space:]')
  gz=$(gzip -9 -c "$pkg/gema_wasm_bg.wasm" | wc -c | tr -d '[:space:]')
  if ! "$publish"; then warn 'Se mide pkg/ existente; el build y el gate quedan pendientes.'; fi
  python3 -c 'import sys
print("Artefacto: {:,} bytes crudos; {:,} bytes gzip-9.".format(*map(int, sys.argv[1:])))' "$raw" "$gz"
  if ! python3 -c 'import pathlib,re,sys
text=pathlib.Path("README.md").read_text()
match=re.search(r"WASM bundle size.*?(?=\n- |\Z)", text, re.S)
section=match.group() if match else ""
sizes=re.findall(r"\(([\d,]+) bytes\)", section)
expected=[str(int(n.replace(",", ""))) for n in sizes]
ok=expected == sys.argv[1:3] and "`wasm-v"+sys.argv[3]+"`" in section
if not ok:
    print("README: cifras/tag no coinciden; bytes declarados: " + str(expected), file=sys.stderr)
sys.exit(0 if ok else 1)' "$raw" "$gz" "$version"; then
    block 'Actualizar a mano las cifras y el tag WASM del README antes de publicar'
  else
    printf 'README: tamaños y tag coinciden.\n'
  fi
else
  "$publish" && die 'No se construyó pkg/gema_wasm_bg.wasm.'
  warn 'No existe pkg/gema_wasm_bg.wasm; tamaño, gate y cifras del README pendientes de construir.'
fi

remote_tag=$(remote_ref "refs/tags/$tag")
tag_commit=$(remote_ref "refs/tags/$tag^{}")
if [[ -n $remote_tag ]]; then
  if [[ $tag_commit != "$head" ]]; then
    block "El tag remoto $tag ya está publicado, pero apunta a ${tag_commit:-un tag no anotado}, no a HEAD $head"
  else
    printf 'Tag %s: ya publicado en el mismo commit; se salta.\n' "$tag"
  fi
else
  if git show-ref --verify --quiet "refs/tags/$tag"; then
    [[ $(git cat-file -t "refs/tags/$tag") == tag && $(git rev-parse "$tag^{commit}") == "$head" ]] ||
      die "El tag local $tag no es anotado o apunta a otro commit."
    printf 'Tag local %s: correcto; falta el push.\n' "$tag"
  else
    run git tag -a "$tag" "$head" -m "GemaPDF $version"
  fi
  run git push origin "refs/tags/$tag"
fi

# No confundir 404 (no publicado) con rate limit, fallo de red o servidor.
# Se mantiene cuerpo y estado en memoria; curl no crea archivos ni usa tokens.
http_get() {
  local response
  response=$(curl --silent --show-error --location --connect-timeout 10 --max-time 30 \
    --user-agent gemapdf-release --write-out $'\n%{http_code}' "$1") || die "Falló la consulta a $1."
  http_status=${response##*$'\n'}
  http_body=${response%$'\n'*}
  case "$http_status" in
    200|404) ;;
    *) die "HTTP $http_status al consultar $1." ;;
  esac
}
wait_index() {
  local crate=$1 attempt
  for ((attempt=1; attempt<=10; attempt++)); do
    http_get "https://index.crates.io/${crate:0:2}/${crate:2:2}/$crate"
    if [[ $http_status == 200 ]] && python3 -c 'import json,sys
rows=[json.loads(line) for line in sys.stdin if line.strip()]
sys.exit(0 if any(r["vers"] == sys.argv[1] and not r.get("yanked",False) for r in rows) else 1)' "$version" <<< "$http_body"; then
      printf 'Índice: %s %s disponible.\n' "$crate" "$version"
      return
    fi
    printf 'Índice: esperando %s %s (%s/10).\n' "$crate" "$version" "$attempt"
    if (( attempt < 10 )); then sleep 30; fi
  done
  die "$crate $version no apareció en el índice; reanudar cuando esté disponible."
}
for crate in gema-jpx gema-compress gema-edit gema-cli gema-wasm; do
  http_get "https://crates.io/api/v1/crates/$crate/$version"
  if [[ $http_status == 200 ]]; then
    python3 -c 'import json,sys
v=json.load(sys.stdin)["version"]
sys.exit(0 if v["crate"] == sys.argv[1] and v["num"] == sys.argv[2] and not v["yanked"] else 1)' "$crate" "$version" <<< "$http_body" ||
      die "Respuesta inesperada o versión retirada de crates.io: $crate $version."
    printf 'Crate %s %s: ya publicado; se salta.\n' "$crate" "$version"
    # Una ejecución previa pudo parar después del upload y antes del índice.
    if "$publish"; then wait_index "$crate"; fi
  else
    run cargo publish -p "$crate" --registry crates-io --locked
    if "$publish"; then
      wait_index "$crate"
    else
      printf '+ esperar %s %s en index.crates.io (10 intentos, 30 s entre intentos)\n' "$crate" "$version"
    fi
  fi
done

temp_dir=''
worktree=''
staging=''
cleanup() {
  local status=$?
  trap - EXIT
  if [[ -n $worktree && -d $worktree ]]; then
    # --force sólo elimina nuestro worktree efímero si falló antes del commit.
    run git worktree remove --force "$worktree" || status=1
  fi
  if "$publish" && [[ -n $staging && -d $staging ]]; then rm -rf "$staging" || status=1; fi
  if "$publish" && [[ -n $temp_dir && -d $temp_dir ]]; then rmdir "$temp_dir" || status=1; fi
  exit "$status"
}
trap cleanup EXIT

if [[ -n $(remote_ref "refs/tags/$wasm_tag") ]]; then
  printf 'npm: %s ya publicado; se salta la rama npm.\n' "$wasm_tag"
else
  remote_npm=$(remote_ref refs/heads/npm)
  [[ -n $remote_npm ]] || die 'No existe la rama npm en origin.'
  # Actualizar origin/npm sólo en publicación; el dry-run no hace fetch.
  run git fetch origin refs/heads/npm:refs/remotes/origin/npm
  message="release: gema-wasm v$version desde main@$short_head"
  # Los co-autores del commit de release de main, si los tiene.
  coauthors=$(git log -1 --format=%B "$head" | awk '/^(Co-Authored-By|Claude-Session):/ { print }')
  message_args=(-m "$message")
  if [[ -n $coauthors ]]; then message_args+=(-m "$coauthors"); fi
  if "$publish"; then
    temp_dir=$(mktemp -d "${TMPDIR:-/tmp}/gemapdf-release.XXXXXX")
    staging="$temp_dir/package"
    bash scripts/prepare-npm.sh "$root/crates/gema-wasm" "$staging"
    for manifest in package.json compress/package.json edit/package.json; do
      python3 -c 'import json,sys
sys.exit(0 if json.load(open(sys.argv[1]))["version"] == sys.argv[2] else 1)' "$staging/$manifest" "$version" ||
        die "La versión de $manifest no coincide."
    done
  fi
  if git show-ref --verify --quiet "refs/tags/$wasm_tag"; then
    # Reanudar después del commit/tag si el push de npm falló.
    [[ $(git cat-file -t "refs/tags/$wasm_tag") == tag && $(git log -1 --format=%s "$wasm_tag") == "$message" ]] ||
      die "El tag local $wasm_tag no corresponde a esta release."
    if "$publish"; then
      # Compara también el manifiesto transformado y todos los archivos parciales.
      while IFS= read -r file; do
        [[ $(git rev-parse "$wasm_tag:$file") == "$(git hash-object "$staging/$file")" ]] ||
          die "El tag local $wasm_tag no contiene el artefacto esperado: $file."
      done < <(cd "$staging" && find . -type f | sed 's|^./||')
    else
      printf '+ comprobar artefactos completos y parciales contra %s antes del push\n' "$wasm_tag"
    fi
    npm_commit=$(git rev-parse "$wasm_tag^{commit}")
    run git push --atomic origin "$npm_commit:refs/heads/npm" "refs/tags/$wasm_tag"
  else
    if ! "$publish"; then
      printf '+ mktemp -d (directorio temporal para el worktree npm)\n'
      temp_dir="${TMPDIR:-/tmp}/gemapdf-release.DRY-RUN"
      staging="$temp_dir/package"
      run bash scripts/prepare-npm.sh "$root/crates/gema-wasm" "$staging"
    fi
    worktree="$temp_dir/npm"
    run git worktree add --detach "$worktree" origin/npm
    for file in "${files[@]}"; do run cp -R "$staging/$file" "$worktree/"; done
    run git -C "$worktree" add -- "${files[@]}"
    # La rama npm no tiene Cargo.toml: el hook de pre-commit (Rust) del repo falla ahí.
    run git -C "$worktree" -c core.hooksPath=/dev/null commit "${message_args[@]}"
    run git -C "$worktree" tag -a "$wasm_tag" -m "gema-wasm $version"
    run git -C "$worktree" push --atomic origin HEAD:refs/heads/npm "refs/tags/$wasm_tag"
    run git worktree remove "$worktree"
    worktree=''
  fi
fi

printf '\nPasos manuales restantes:\n'
printf '  Portfolio (en un worktree desde origin/main): dependencia gema-wasm a %s, EXPORT_PRODUCER,\n' "$wasm_tag"
printf '  npm ci, npm test, npm run build, commit y push.\n'
printf '  Deploy en dos pasos: rsync de dist/ sin --delete; esperar ~10 min (CDN); rsync --delete --dry-run\n'
printf '  y revisar las líneas "deleting"; recién entonces rsync --delete.\n'
if ! "$publish"; then
  printf 'Dry-run terminado: %s bloqueo(s) de publicación; no se ejecutaron mutaciones.\n' "$blockers"
fi
