package main

import (
	"fmt"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"os"
)

func main() {
	if len(os.Args) != 3 {
		fmt.Fprintln(os.Stderr, "Use input declaration and output path")
		os.Exit(125)
	}
	source, err := os.ReadFile(os.Args[1])
	if err != nil {
		fail(err)
	}
	result, err := storage.CompilePlatformDeclaration(source)
	if err != nil {
		fail(err)
	}
	if err = os.WriteFile(os.Args[2], result, 0600); err != nil {
		fail(err)
	}
}
func fail(err error) { fmt.Fprintln(os.Stderr, err); os.Exit(1) }
