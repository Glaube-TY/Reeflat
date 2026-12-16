package storage

import (
	"io"
	"os"

	"golang.org/x/sys/windows"
)

type deviceUseHandle windows.Handle

func (h deviceUseHandle) Close() error { return windows.CloseHandle(windows.Handle(h)) }

func lockDevice(identity string) (io.Closer, error) {
	name, err := windows.UTF16PtrFromString("Global\\ReeflatDevice-" + identity)
	if err != nil {
		return nil, err
	}
	handle, err := windows.CreateMutex(nil, false, name)
	if err != nil {
		if handle != 0 {
			windows.CloseHandle(handle)
		}
		return nil, err
	}
	return deviceUseHandle(handle), nil
}

func lockFile(file *os.File) error {
	return windows.LockFileEx(windows.Handle(file.Fd()), windows.LOCKFILE_EXCLUSIVE_LOCK|windows.LOCKFILE_FAIL_IMMEDIATELY,
		0, 1, 0, &windows.Overlapped{})
}

type heldFileID struct {
	volume, high, low uint32
}

func singleFileID(file *os.File) (heldFileID, error) {
	var info windows.ByHandleFileInformation
	if err := windows.GetFileInformationByHandle(windows.Handle(file.Fd()), &info); err != nil {
		return heldFileID{}, err
	}
	if info.NumberOfLinks != 1 || info.FileAttributes&(windows.FILE_ATTRIBUTE_REPARSE_POINT|windows.FILE_ATTRIBUTE_DIRECTORY) != 0 {
		return heldFileID{}, ErrUnsafePath
	}
	return heldFileID{info.VolumeSerialNumber, info.FileIndexHigh, info.FileIndexLow}, nil
}

func (f *heldFile) singleFileInfo() (os.FileInfo, error) {
	id, err := singleFileID(f.file)
	if err != nil {
		return nil, err
	}
	if f.identity == nil {
		f.fileID = id
		return f.file.Stat()
	}
	if f.fileID != id {
		return nil, ErrUnsafePath
	}
	return f.identity, nil
}

func singleLink(file *os.File) error {
	_, err := singleFileID(file)
	return err
}

func checkLinkCount(file *os.File, _ os.FileInfo) error {
	return singleLink(file)
}
