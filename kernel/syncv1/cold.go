package syncv1

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"io"
)

const ColdMedia = "application/vnd.reeflat.cold-v1+segments"

type ColdCut struct {
	Watermark
	Space, Receiver, Generation, Hub, State, History string
	Key                                              []byte
}

func (cut ColdCut) ID() string {
	body, _ := json.Marshal(cut)
	hash := sha256.Sum256(append([]byte(ColdMedia+"\n"), body...))
	return hex.EncodeToString(hash[:])
}

type ColdSource interface {
	ColdPosition(context.Context, Peer) (ColdCut, error)
	ExportCold(context.Context, Peer, ColdCut, io.Writer) error
}
