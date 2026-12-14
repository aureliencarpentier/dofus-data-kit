use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub struct Response {
    pub status: u16,
    pub body: String,
    pub headers: Vec<(&'static str, &'static str)>,
    pub delay: Duration,
    pub body_delay: Duration,
}

impl Response {
    pub fn new(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
            headers: Vec::new(),
            delay: Duration::ZERO,
            body_delay: Duration::ZERO,
        }
    }
}

pub struct Server {
    pub url: String,
    requests: Arc<Mutex<Vec<reqwest::Url>>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Server {
    pub fn start(
        respond: impl Fn(&reqwest::Url, usize) -> Response + Send + Sync + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock HTTP server");
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let origin = url.clone();
            let requests = requests.clone();
            let stop = stop.clone();
            let respond = Arc::new(respond);
            thread::spawn(move || {
                let mut connections = Vec::new();
                while !stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((socket, _)) => {
                            let (origin, requests, respond) =
                                (origin.clone(), requests.clone(), respond.clone());
                            connections.push(thread::spawn(move || {
                                serve(socket, &origin, &requests, &*respond)
                            }));
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2))
                        }
                        Err(error) => panic!("mock HTTP accept failed: {error}"),
                    }
                }
                for connection in connections {
                    connection.join().unwrap();
                }
            })
        };
        Self {
            url,
            requests,
            stop,
            worker: Some(worker),
        }
    }

    pub fn requests(&self) -> Vec<reqwest::Url> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap();
        }
    }
}

fn serve(
    mut socket: TcpStream,
    origin: &str,
    requests: &Mutex<Vec<reqwest::Url>>,
    respond: &impl Fn(&reqwest::Url, usize) -> Response,
) {
    // Accepted sockets can inherit nonblocking mode from the listener on BSD.
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut reader = BufReader::new(&socket);
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or_default() == 0 {
        return;
    }
    let path = line.split_ascii_whitespace().nth(1).unwrap();
    let url = reqwest::Url::parse(&format!("{origin}{path}")).unwrap();
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap_or_default() == 0 || line == "\r\n" {
            break;
        }
    }
    let index = {
        let mut requests = requests.lock().unwrap();
        requests.push(url.clone());
        requests.len() - 1
    };
    let response = respond(&url, index);
    thread::sleep(response.delay);
    let mut message = format!(
        "HTTP/1.1 {} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        response.status,
        response.body.len()
    );
    for (name, value) in response.headers {
        message.push_str(&format!("{name}: {value}\r\n"));
    }
    message.push_str("\r\n");
    if response.body_delay.is_zero() {
        message.push_str(&response.body);
        let _ = socket.write_all(message.as_bytes());
    } else if socket.write_all(message.as_bytes()).is_ok() {
        thread::sleep(response.body_delay);
        let _ = socket.write_all(response.body.as_bytes());
    }
}

pub fn page(total: usize, limit: usize, skip: usize, data: &str) -> Response {
    Response::new(
        200,
        format!(r#"{{"total":{total},"limit":{limit},"skip":{skip},"data":{data}}}"#),
    )
}

pub fn query(url: &reqwest::Url, key: &str) -> Vec<String> {
    url.query_pairs()
        .filter_map(|(name, value)| (name == key).then(|| value.into_owned()))
        .collect()
}
