# Errors defining a function are on the line where it ends.
function sys$read
{
	echo x
}
f\x()
{
:
}
func() { echo func; }
readonly -f func
func()
{
	echo bar
}
# A quoted name is read, then refused; so is <(:).
function "x y" { :; }
<(:) ()
{
	echo $FUNCNAME
}
type '<(:)' >/dev/null 2>&1 || echo not a function
# declare -f: `function' only before a name that reads as an assignment.
function 11111 { :; }
function a=2 { :; }
function a-b { :; }
function !! { :; }
function a/b { :; }
function if { :; }
declare -f 11111 a=2 a-b !! a/b if
set -o posix
declare -f
