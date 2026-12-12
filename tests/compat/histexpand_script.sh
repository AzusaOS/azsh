# History and `!` expansion in a script: lines are read one at a time
# once they are on, expanded, and recorded.
set -o history
set -H
echo a b c d e
echo !!:z
echo !!:
echo after errors
echo !?d?:%
echo xwhix.c xwhix.html xwhix.h
echo !?.h?:%
case p in [!A-Z]) echo bracket ok;; esac
echo ok # !1200
shopt -q nosuch 2>/dev/null; echo a b c d 2>/dev/null
echo !shopt-1
echo !shopt*
echo $((1+2))
echo !!:1
echo "$( echo '!' )" "$( echo "!" )" $( echo ! )
echo '!' "\!"
(echo !)
echo !>/dev/null
echo two four
echo !:2:p ; echo !$
histchars='%^#'
echo x y
echo %%:1 !!
echo %% !!
histchars=
while read -r l; do echo "$l"; done <<END
!! stays in a here-document
END
for f in 1 2; do
	echo !-1
done
HISTIGNORE='history*'
history
HISTSIZE=3
history
history -c
echo y
history
# Lines that go on with a quoted string start in it.
unset histchars
echo b
echo 'x
!!'
echo "y
!!"
set +o history
echo !!
