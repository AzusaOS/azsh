# Errors defining a function are on the line where it ends.
func() { echo func; }
readonly -f func
func()
{
	echo bar
}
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
