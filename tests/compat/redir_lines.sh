# Redirection errors of compound commands are on the line of the redirections.
echo start
while false
do
  :
done < /nonexistent/a
if true
then
  :
fi > /nonexistent/b
{
  echo x
} 2> /nonexistent/c
for i in 1
do :; done < /nonexistent/d
case x in
  x) ;;
esac < /nonexistent/e
(
 :
) < /nonexistent/f
f() {
  :
} < /nonexistent/g
f
[[ x ]] < /nonexistent/h
(( 1 )) < /nonexistent/i
echo end
(
  :
) < /nonexistent/j | :
x=1
{ echo $LINENO; } 2>/dev/null
