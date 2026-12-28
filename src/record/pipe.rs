//! The file the encoder believes it writes to: hands its bytes to a channel instead.
use crate::record::store::Cmd;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::mpsc::Sender;
use windows::Win32::Foundation::E_NOTIMPL;
use windows::Win32::Media::MediaFoundation::*;
use windows::core::*;

#[implement(IMFByteStream)]
pub struct Pipe {
    out: Sender<Cmd>,
    /// (position, length).
    at: Mutex<(u64, u64)>,
    /// Lengths of the writes whose end has not been asked for yet.
    ended: Mutex<VecDeque<u32>>,
}

impl Pipe {
    pub fn create(out: Sender<Cmd>) -> IMFByteStream {
        Pipe { out, at: Mutex::new((0, 0)), ended: Mutex::default() }.into()
    }
}

impl IMFByteStream_Impl for Pipe_Impl {
    fn GetCapabilities(&self) -> Result<u32> {
        Ok(MFBYTESTREAM_IS_WRITABLE | MFBYTESTREAM_IS_SEEKABLE)
    }
    fn GetLength(&self) -> Result<u64> {
        Ok(self.at.lock().unwrap().1)
    }
    fn SetLength(&self, length: u64) -> Result<()> {
        self.at.lock().unwrap().1 = length;
        Ok(())
    }
    fn GetCurrentPosition(&self) -> Result<u64> {
        Ok(self.at.lock().unwrap().0)
    }
    fn SetCurrentPosition(&self, position: u64) -> Result<()> {
        self.at.lock().unwrap().0 = position;
        Ok(())
    }
    fn IsEndOfStream(&self) -> Result<BOOL> {
        let at = self.at.lock().unwrap();
        Ok((at.0 >= at.1).into())
    }
    fn Read(&self, _: *mut u8, _: u32, _: *mut u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn BeginRead(&self, _: *mut u8, _: u32, _: Ref<IMFAsyncCallback>, _: Ref<IUnknown>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn EndRead(&self, _: Ref<IMFAsyncResult>) -> Result<u32> {
        Err(E_NOTIMPL.into())
    }
    fn Write(&self, data: *const u8, length: u32) -> Result<u32> {
        let mut at = self.at.lock().unwrap();
        let bytes = unsafe { std::slice::from_raw_parts(data, length as usize) }.to_vec();
        // Nobody listens any more once the recording has failed; the encoder may still finish.
        let _ = self.out.send(Cmd::Bytes(at.0, bytes));
        at.0 += length as u64;
        at.1 = at.1.max(at.0);
        Ok(length)
    }
    fn BeginWrite(&self, data: *const u8, length: u32, callback: Ref<IMFAsyncCallback>, state: Ref<IUnknown>) -> Result<()> {
        self.Write(data, length)?;
        self.ended.lock().unwrap().push_back(length);
        unsafe { MFInvokeCallback(&MFCreateAsyncResult(None::<&IUnknown>, callback.as_ref(), state.as_ref())?) }
    }
    fn EndWrite(&self, _: Ref<IMFAsyncResult>) -> Result<u32> {
        Ok(self.ended.lock().unwrap().pop_front().unwrap_or(0))
    }
    fn Seek(&self, origin: MFBYTESTREAM_SEEK_ORIGIN, offset: i64, _: u32) -> Result<u64> {
        let mut at = self.at.lock().unwrap();
        at.0 = if origin == msoBegin { offset as u64 } else { at.0.saturating_add_signed(offset) };
        Ok(at.0)
    }
    fn Flush(&self) -> Result<()> {
        Ok(())
    }
    fn Close(&self) -> Result<()> {
        Ok(())
    }
}
