use anyhow::Result;
use enigo::{Direction, Enigo, Key, Keyboard, Settings};

/// Ctrl+V を送る。クリップボードの設定・復元は呼び出し側 (injector/mod.rs) が行う。
pub fn send_paste() -> Result<()> {
    let mut enigo = Enigo::new(&Settings::default())?;
    enigo.key(Key::Control, Direction::Press)?;
    enigo.key(Key::Unicode('v'), Direction::Click)?;
    enigo.key(Key::Control, Direction::Release)?;
    Ok(())
}
