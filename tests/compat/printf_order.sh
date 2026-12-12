# Output and errors of printf keep their order: each pass of the format
# is written out before the next one starts.
printf '%d\n' 1 x 2
printf '%s %d\n' a b c d
printf '%d|' 1 2 x 3; echo
printf '%s\n' ok >&-
echo "[$?]"
