package main
import "fmt"
type Table struct{ Rows []string }
func (t Table) Format(f fmt.State, verb rune) { w, ok := f.Width(); fmt.Fprintf(f, "verb=%c width=%d,%v plus=%v sharp=%v", verb, w, ok, f.Flag('+'), f.Flag('#')) }
func main() { t := Table{[]string{"a", "b"}}; fmt.Printf("[%v] [%40v] [%#v] [%d rows]\n", t, t, t, len(t.Rows)); fmt.Printf("[%v] [%+v] [%T]\n", struct{ A int }{1}, struct{ A int }{1}, t) }
