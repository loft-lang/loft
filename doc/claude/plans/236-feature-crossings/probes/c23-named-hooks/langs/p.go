package main
import ("fmt"; "iter"; "slices"; "strings"; "io")
func main() {
  next, stop := iter.Pull(slices.Values([]string{"a", "b", "c"})); defer stop()
  a, _ := next(); b, _ := next()
  r := strings.NewReader("abc"); r.ReadByte(); pos, _ := r.Seek(0, io.SeekCurrent)
  fmt.Println("go", a, b, "| Seek(0, SeekCurrent)", pos)
}
