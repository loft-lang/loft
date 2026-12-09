package main

import (
	"fmt"
	"os"
)

func main() {
	e, eok := os.LookupEnv("LOFT_S09_EMPTY")
	u, uok := os.LookupEnv("LOFT_S09_UNSET")
	fmt.Printf("Getenv %q %q | LookupEnv %q %v %q %v\n", os.Getenv("LOFT_S09_EMPTY"), os.Getenv("LOFT_S09_UNSET"), e, eok, u, uok)
}
