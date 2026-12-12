# Tildes in arguments written as assignments, in and out of POSIX mode.
HOME=/h
export a=~/x b=x:~/y; echo "$a $b"
declare c=~/x d=x:~; echo "$c $d"
local_test() { local e=~ f=a:~; echo "$e $f"; }; local_test
echo g=~ h=x:~ ~
command export i=~; echo "$i"
j=~ k=x:~:~ env_test=1; echo "$j $k"
readonly l=~/r; echo $l
eval 'm=~'; echo $m
echo ${n:=~} $n
set -o posix
export a=~/x b=x:~/y; echo "$a $b"
declare c=~/x d=x:~; echo "$c $d"
local_test() { local e=~ f=a:~; echo "$e $f"; }; local_test
echo g=~ h=x:~ ~
command export i=~; echo "$i"
j=~ k=x:~:~ env_test=1; echo "$j $k"
readonly l=~/r; echo $l
eval 'm=~'; echo $m
echo ${n:=~} $n
