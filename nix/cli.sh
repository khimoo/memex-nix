usage() {
  echo "memex init | clone URL | status | backup DEST | restore BACKUP DEST"
  if [[ -n ${sync:-} ]]; then echo "memex setup | sync"; fi
}

fail() { echo "$*" >&2; exit 1; }

require_vault() {
  if [[ ! -d "$1/.git" || -L "$1/.git" ]] ||
     ! git -C "$1" rev-parse --is-inside-work-tree >/dev/null; then
    fail "独立した Git Vault が見つかりません: $1"
  fi
}

# 途中のコピーを復元先として扱わず、同時に作られた宛先も置き換えない。
stage() {
  [[ -n $1 && ! -e $1 && ! -L $1 ]] || fail "未使用の保存先を指定してください"
  dest=$(realpath -m -- "$1")
  if [[ $# == 2 ]]; then
    [[ "$dest/" != "$2/"* && "$dest/" != "$root/"* ]] ||
      fail "コピー元と Vault の外を指定してください"
  fi
  parent=$(dirname -- "$dest")
  umask 077
  mkdir -p -- "$parent"
  tmp=$(mktemp -d "$parent/.memex.XXXXXXXX")
  trap cleanup EXIT
}

cleanup() {
  # git-annex のオブジェクトを含むディレクトリはコピー先でも書き込み不可になる。
  if [[ -d "$tmp/vault" ]]; then
    find "$tmp/vault" -type d -exec chmod u+rwx {} +
  fi
  rm -rf -- "$tmp"
}

publish() {
  mv -Tn -- "$tmp/vault" "$dest"
  [[ ! -d "$tmp/vault" ]] || fail "保存先が既に存在します"
  echo "$dest"
}

case "${1:---help}" in
  -h|--help) usage ;;
  init)
    [[ $# == 1 ]] || fail "memex init"
    [[ ! -e "$vault" && ! -L "$vault" ]] || fail "Vault は既に存在します"
    "$init" "$vault"
    "$exclude" "$vault"
    "$seed" "${seed_args[@]}" "$vault"
    ;;
  clone)
    [[ $# == 2 ]] || fail "memex clone URL"
    stage "$vault"
    git clone -- "$2" "$tmp/vault"
    "$exclude" "$tmp/vault"
    publish
    ;;
  apply-excludes)
    "$exclude" "$vault"
    ;;
  setup|sync)
    [[ $# == 1 ]] || fail "memex $1"
    [[ -n ${sync:-} ]] || fail "services.memex.sync.enable が無効です"
    if [[ $1 == setup ]]; then exec "$setup"; else exec "$sync"; fi
    ;;
  status)
    [[ $# == 1 ]] || fail "memex status"
    echo "Vault  $vault"
    require_vault "$vault"
    git --no-optional-locks -C "$vault" status --short --branch
    if [[ -z ${sync:-} ]]; then
      echo "git-annex による同期は無効です"
    elif git -C "$vault" config --get annex.uuid >/dev/null &&
         git -C "$vault" config --get "remote.$remote.annex-uuid" >/dev/null; then
      echo "git-annex 設定済み  $remote"
    else
      echo "git-annex 未設定  memex setup で設定できます"
    fi
    ;;
  backup|restore)
    if [[ $1 == backup ]]; then
      [[ $# == 2 ]] || fail "memex backup DEST"
      source_dir=$(realpath -e -- "$vault")
    else
      [[ $# == 3 ]] || fail "memex restore BACKUP DEST"
      source_dir=$(realpath -e -- "$2")
    fi
    require_vault "$source_dir"
    root=$(realpath -m -- "$vault")
    stage "${!#}" "$source_dir"
    if [[ $1 == restore ]]; then excludes=(); fi
    rsync -aH "${excludes[@]}" -- "$source_dir/" "$tmp/vault/"
    changes=$(rsync -aHcin --delete "${excludes[@]}" -- "$source_dir/" "$tmp/vault/")
    [[ -z $changes ]] || fail "コピー中に内容が変わりました。再実行してください"
    chmod 700 "$tmp/vault"
    publish
    ;;
  *) usage >&2; exit 2 ;;
esac
