// Local test driver only. Proxies JSONL to the Go SDK; no HTTP or keys on argv.
package main

import (
    "bufio"
    "encoding/json"
    "os"

    "github.com/Tushar010402/qauth-go/qauth/v3"
)

func main() {
    client,err:=v3.NewNativeClient(os.Getenv("QAUTH_NATIVE_ENGINE"))
    if err!=nil{os.Exit(1)}
    defer client.Close()
    input:=bufio.NewScanner(os.Stdin);input.Buffer(make([]byte,4096),131072)
    output:=json.NewEncoder(os.Stdout)
    for input.Scan(){
        var fields map[string]any
        if json.Unmarshal(input.Bytes(),&fields)!=nil || fields==nil{
            if output.Encode(map[string]any{"ok":false,"error":"invalid_request"})!=nil{return};continue
        }
        op,ok:=fields["op"].(string);delete(fields,"op")
        if !ok{if output.Encode(map[string]any{"ok":false,"error":"invalid_request"})!=nil{return};continue}
        result,err:=client.Call(op,fields)
        if err!=nil{
            if output.Encode(map[string]any{"ok":false,"error":"invalid_request"})!=nil{return}
        }else{
            if output.Encode(map[string]any{"ok":true,"value":result})!=nil{return}
        }
    }
}
