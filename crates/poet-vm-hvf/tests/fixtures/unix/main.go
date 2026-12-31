// Run with go run main.go inside a writable world with the Go toolchain.
package main

import (
	"fmt"
	"io"
	"log"
	"net"
	"os"
	"os/exec"
)

const path = "/tmp/repro.sock"

func main() {
	if len(os.Args) > 1 {
		conn, err := net.Dial("unix", path)
		if err != nil {
			log.Fatal(err)
		}
		defer conn.Close()
		if _, err := io.WriteString(conn, "ping"); err != nil {
			log.Fatal(err)
		}
		var reply [4]byte
		if _, err := io.ReadFull(conn, reply[:]); err != nil || string(reply[:]) != "pong" {
			log.Fatalf("read %q (%v)", reply, err)
		}
		return
	}
	listener, err := net.Listen("unix", path)
	if err != nil {
		log.Fatal(err)
	}
	fmt.Println(listener.Addr())
	child := exec.Command(os.Args[0], "client")
	child.Stderr = os.Stderr
	if err := child.Start(); err != nil {
		log.Fatal(err)
	}
	conn, err := listener.Accept()
	if err != nil {
		log.Fatal(err)
	}
	var request [4]byte
	if _, err := io.ReadFull(conn, request[:]); err != nil || string(request[:]) != "ping" {
		log.Fatalf("read %q (%v)", request, err)
	}
	if _, err := io.WriteString(conn, "pong"); err != nil {
		log.Fatal(err)
	}
	conn.Close()
	if err := child.Wait(); err != nil {
		log.Fatal(err)
	}
	if err := listener.Close(); err != nil {
		log.Fatal(err)
	}
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		log.Fatalf("socket path after close (%v)", err)
	}
	fmt.Println("ping pong")
}
