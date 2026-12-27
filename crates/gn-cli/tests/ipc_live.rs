//! Integración en vivo EditorApp + binario `zenith` por TCP: abrir un
//! proyecto escribe `.zenith/ipc.port` y la CLI ejecuta comandos sobre el
//! `World` activo del editor.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use gn_editor::app::EditorApp;
use gn_i18n::I18n;

fn temp_project_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gng_ipc_live_{}_{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn run_cli(app: &mut EditorApp, cwd: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_zenith"));
    command
        .args(args)
        .current_dir(cwd)
        .env_remove("ZENITH_IPC_PORT")
        .env_remove("ZENITH_PROJECT_DIR")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in envs {
        command.env(key, value);
    }
    let child = command.spawn().expect("lanzar zenith");
    let handle = std::thread::spawn(move || child.wait_with_output());
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        app.poll_ipc();
        if handle.is_finished() {
            return handle
                .join()
                .expect("hilo de espera de zenith")
                .expect("salida de zenith");
        }
        assert!(
            Instant::now() < deadline,
            "zenith {args:?} no respondió en 15 s"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn editor_app_writes_ipc_port_and_serves_zenith_cli() {
    let dir = temp_project_dir("live");
    let outside = temp_project_dir("outside");
    std::fs::create_dir_all(&outside).expect("carpeta fuera del proyecto");
    gn_editor::project::Project::create(&dir, "IPC Live").expect("crear proyecto");

    let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
    app.open_project_from(&dir)
        .expect("abrir proyecto en el editor");

    let port_file = dir.join(".zenith").join("ipc.port");
    let port_text = std::fs::read_to_string(&port_file).expect("ipc.port escrito al abrir");
    let port: u16 = port_text
        .trim()
        .parse()
        .expect("ipc.port contiene un puerto válido");
    assert_ne!(port, 0, "el puerto IPC debe ser real");

    // `zenith list` descubre el puerto subiendo desde el cwd (raíz del proyecto).
    let list = run_cli(&mut app, &dir, &["list"], &[]);
    assert!(
        list.status.success(),
        "zenith list falló: {}",
        String::from_utf8_lossy(&list.stderr)
    );
    let list_stdout = String::from_utf8_lossy(&list.stdout);
    assert!(
        !list_stdout.trim().is_empty(),
        "zenith list no devolvió entidades"
    );
    assert!(
        !list_stdout.contains("editor is not running"),
        "{list_stdout}"
    );

    // `zenith create cube` desde fuera del proyecto: usa ZENITH_IPC_PORT y
    // ZENITH_PROJECT_DIR, como los inyecta la Terminal del editor.
    let port_value = port.to_string();
    let root_value = dir.to_string_lossy().into_owned();
    let create = run_cli(
        &mut app,
        &outside,
        &["create", "cube"],
        &[
            ("ZENITH_IPC_PORT", port_value.as_str()),
            ("ZENITH_PROJECT_DIR", root_value.as_str()),
        ],
    );
    assert!(
        create.status.success(),
        "zenith create cube falló: {}",
        String::from_utf8_lossy(&create.stderr)
    );
    let create_stdout = String::from_utf8_lossy(&create.stdout);
    assert!(create_stdout.contains("created cube"), "{create_stdout}");
    let created_name = create_stdout
        .split('\'')
        .nth(1)
        .unwrap_or("cube")
        .to_string();

    // El comando mutó el World del editor: `list` ya incluye la entidad.
    let list_after = run_cli(&mut app, &dir, &["list"], &[]);
    assert!(
        list_after.status.success(),
        "zenith list tras create falló: {}",
        String::from_utf8_lossy(&list_after.stderr)
    );
    let after_stdout = String::from_utf8_lossy(&list_after.stdout);
    assert!(
        after_stdout
            .split(',')
            .any(|name| name.trim() == created_name),
        "el cubo creado por la CLI debe aparecer en list: {after_stdout}"
    );

    drop(app);
    assert!(
        !port_file.exists(),
        "al cerrar el editor se retira .zenith/ipc.port"
    );
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&outside);
}
