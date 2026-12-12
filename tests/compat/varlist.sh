# Variable listings and the variables a shell starts with: local -p,
# local -, OLDPWD, SHELLOPTS/BASHOPTS, PPID/OPTIND/OPTERR attributes,
# computed variables in declare -p / set listings.
f() {
    local z=1 a=2 m
    local -a c=(1 2)
    local -i n=3
    local -p
    echo ==
    local
    echo ==
    local -x
    g
}
g() { local q=1; local -p; }
f
h() { local -; set -u -o noglob; echo "in: $-"; local -p; }
h
echo "out: $-"
k() { set -f; }
j() { local -; k; echo "in: $-"; }
j; echo "out: $-"
declare -p OLDPWD; echo "${OLDPWD-unset}"
d=$PWD; cd /; [[ $OLDPWD == "$d" ]] && echo same
declare -p OLDPWD | while read -r a b c; do echo "$a $b ${c%%=*}"; done
declare -p OPTIND OPTERR TERM
declare -p PPID | while read -r a b c; do echo "$a $b ${c%%=*}"; done
echo "$SHELLOPTS"
set -u; echo "$SHELLOPTS"; set +u
shopt -s extglob; echo "$BASHOPTS"; shopt -u extglob
SHELLOPTS=x; echo $?
(unset BASHOPTS); echo $?
export SHELLOPTS; set -o noglob
"$BASH" -c 'echo $-'
set +o noglob
BASHOPTS=nullglob:dotglob "$BASH" -c 'shopt nullglob dotglob extglob'
declare -p | while read -r a b c; do case $c in RANDOM*|SECONDS*|LINENO*|BASHPID*|EPOCH*|DIRSTACK*|GROUPS*|FUNCNAME*|BASH_SOURCE*|BASH_LINENO*|BASH_COMMAND*|BASH_SUBSHELL*|COMP_WORDBREAKS*) echo "$a $b $c";; esac; done
set | while IFS= read -r l; do case $l in RANDOM*|SECONDS*|LINENO*|BASHPID*|DIRSTACK*|GROUPS*|BASH_SOURCE*|BASH_LINENO*) echo "$l";; esac; done
f() { echo "$BASH_ARGV0"; BASH_ARGV0=zz; echo "$0"; }; f
x=$'a\xffé\x01'; declare -p x; set | while IFS= read -r l; do case $l in x=*) echo "$l";; esac; done
printf '%q\n' "$x" $'\xff' é $'é\x80'; echo "${x@Q}"
declare -A K=([$'\xff']=1 [é]=2); declare -p K
for v in 'a b' a '' a=b a~ '~a' a:~b a# '#a' 'a!' 'a{' 'a^b' "a'b" é; do x=$v; set | while IFS= read -r l; do case $l in x=*) echo "$l";; esac; done; done
BASH_SUBSHELL=9; echo $BASH_SUBSHELL; (echo $BASH_SUBSHELL)
(readonly RANDOM; RANDOM=1; echo $?)
(declare -n ca=cb cb=ca; echo "[$ca]"; unset ca; echo $?; declare -p ca cb; declare -n cc=cd cd=cc; cc=1; echo notreached)
ea=(); eb=(1)
cnt() { echo $#; }
cnt "${ea[@]+set}"; cnt "${ea[@]-def}"; cnt "${ea[*]+set}"; cnt "${eu+x}"; cnt "${eb[@]+x}"; cnt "x${ea[@]+set}"; cnt "${ea[@]:+set}"
set --; cnt "${@+x}"
