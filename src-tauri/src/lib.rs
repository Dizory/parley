use parley_matrix::{MatrixSession, Message, Room};
use std::sync::Arc;
use tauri::State;
use tokio::sync::Mutex;

#[cfg(desktop)]
mod desktop;

type Result<T> = std::result::Result<T, &'static str>;

struct Account {
    matrix: MatrixSession,
    #[cfg(desktop)]
    routes: desktop::Routes,
}
#[derive(Default)]
struct AppState {
    active: Mutex<Option<Arc<Account>>>,
    #[cfg(desktop)]
    russian: std::sync::atomic::AtomicBool,
    #[cfg(desktop)]
    uncertain: std::sync::atomic::AtomicBool,
}

impl AppState {
    async fn get(&self) -> Result<Arc<Account>> {
        self.active.lock().await.clone().ok_or("no_session")
    }
}

#[tauri::command]
async fn session(state: State<'_, AppState>) -> Result<Option<String>> {
    Ok(state
        .active
        .lock()
        .await
        .as_ref()
        .map(|a| a.matrix.user_id()))
}

#[tauri::command]
async fn login(
    state: State<'_, AppState>,
    homeserver: String,
    user: String,
    password: String,
) -> Result<String> {
    let mut slot = state.active.lock().await;
    if slot.is_some() {
        return Err("already_logged_in");
    }
    let matrix = MatrixSession::login(&homeserver, &user, &password)
        .await
        .map_err(|_| "login_failed")?;
    let id = matrix.user_id();
    #[cfg(desktop)]
    let routes = match desktop::Routes::load(&homeserver, &id) {
        Ok(routes) => routes,
        Err(err) => {
            let _ = matrix.logout().await;
            return Err(err);
        }
    };
    *slot = Some(Arc::new(Account {
        matrix,
        #[cfg(desktop)]
        routes,
    }));
    Ok(id)
}

#[tauri::command]
async fn logout(state: State<'_, AppState>) -> Result<()> {
    let mut slot = state.active.lock().await;
    let Some(account) = slot.take() else {
        return Ok(());
    };
    #[cfg(desktop)]
    let cleared = account.routes.close().await;
    let res = account.matrix.logout().await.map_err(|_| "logout_failed");
    #[cfg(desktop)]
    cleared?;
    res
}

#[tauri::command]
async fn sync_rooms(state: State<'_, AppState>) -> Result<Vec<Room>> {
    #[cfg(desktop)]
    if state
        .uncertain
        .swap(false, std::sync::atomic::Ordering::Relaxed)
    {
        return Err("queue_unconfirmed");
    }
    sync_account(&state).await
}

async fn sync_account(state: &AppState) -> Result<Vec<Room>> {
    let account = state.get().await?;
    let events = account
        .matrix
        .sync_once()
        .await
        .map_err(|_| "sync_failed")?;
    #[cfg(desktop)]
    {
        let ru = state.russian.load(std::sync::atomic::Ordering::Relaxed);
        if !events.is_empty() {
            let routes = account.routes.clone();
            tauri::async_runtime::spawn_blocking(move || routes.dispatch(events, ru))
                .await
                .map_err(|_| "relay_task")??;
        }
    }
    #[cfg(mobile)]
    drop(events);
    Ok(account.matrix.rooms().await)
}

#[tauri::command]
async fn messages(state: State<'_, AppState>, room_id: String) -> Result<Vec<Message>> {
    state
        .get()
        .await?
        .matrix
        .messages(&room_id, 80)
        .await
        .map_err(|_| "history_failed")
}
#[tauri::command]
async fn send(state: State<'_, AppState>, room_id: String, body: String) -> Result<()> {
    if body.len() > 32000 {
        return Err("message_too_long");
    }
    state
        .get()
        .await?
        .matrix
        .send_text(&room_id, &body)
        .await
        .map(|_| ())
        .map_err(|_| "send_failed")
}
#[tauri::command]
async fn create_room(state: State<'_, AppState>, name: String) -> Result<String> {
    state
        .get()
        .await?
        .matrix
        .create_encrypted_room(&name)
        .await
        .map(|r| r.id)
        .map_err(|_| "create_failed")
}
#[tauri::command]
async fn invite(state: State<'_, AppState>, room_id: String, user_id: String) -> Result<()> {
    state
        .get()
        .await?
        .matrix
        .invite(&room_id, &user_id)
        .await
        .map_err(|_| "invite_failed")
}
#[tauri::command]
async fn join(state: State<'_, AppState>, room_id: String) -> Result<()> {
    state
        .get()
        .await?
        .matrix
        .join(&room_id)
        .await
        .map_err(|_| "join_failed")
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(desktop)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--mcp")) {
        if desktop::stdio().is_err() {
            std::process::exit(1);
        }
        return;
    }
    let app = tauri::Builder::default()
        .manage(AppState::default())
        .plugin(tauri_plugin_opener::init());
    #[cfg(desktop)]
    let app = app
        .setup(desktop::setup)
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .invoke_handler(tauri::generate_handler![
            login,
            logout,
            session,
            sync_rooms,
            messages,
            send,
            create_room,
            invite,
            join,
            desktop::bindings,
            desktop::bind,
            desktop::unbind,
            desktop::register_mcp,
            desktop::set_locale
        ]);
    #[cfg(mobile)]
    let app = app.invoke_handler(tauri::generate_handler![
        login,
        logout,
        session,
        sync_rooms,
        messages,
        send,
        create_room,
        invite,
        join
    ]);
    app.run(tauri::generate_context!())
        .expect("Parley initialization failed");
}
