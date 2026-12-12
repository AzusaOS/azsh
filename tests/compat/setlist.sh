# `(set) 2>&1` as autoconf writes it into config.log.
ac_cv_empty=
ac_cv_tab=$'sed -n -e \'s/[\t ]x/y/p\''
ac_cv_plain=yes
ac_cv_space='a b'
show() {
  while IFS= read -r line; do
    case $line in ac_cv_*) printf '%s\n' "$line" ;; esac
  done <<EOF
$(set)
EOF
}
show
set -o posix
show
