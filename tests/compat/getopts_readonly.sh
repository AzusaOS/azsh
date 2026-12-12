# getopts removes a read-only OPTARG (end of options, an error) but cannot
# set it (an option, with or without argument).
OPTARG=5; readonly OPTARG; set -- -a -b -c; getopts a x; declare -p OPTARG; getopts :a x; declare -p OPTARG
readonly OPTARG
getopts a x; declare -p OPTARG
readonly OPTARG=7
getopts a x; declare -p OPTARG; echo $x
readonly OPTARG=7
getopts a x; declare -p OPTARG; echo $x
