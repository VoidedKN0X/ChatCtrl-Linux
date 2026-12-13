// SPDX-License-Identifier: GPL-3.0-only
// chatctrl-call: ChatCtrl's call screen. Shows the bundled Element Call (the same build
// as the Android app) in QtWebEngine, which has WebRTC (this phone's WebKitGTK doesn't).
// The ChatCtrl app runs the Matrix widget driver and talks to this helper over stdio:
//   stdin:  "T <json>" a widget API message for Element Call; "Q" close the call screen
//   stdout: "W <json>" a widget API message from Element Call; "C" the screen was closed
// Only the bundled page, the homeserver's domains and its MatrixRTC service are reachable.

#include <QApplication>
#include <QBuffer>
#include <QFile>
#include <QJsonArray>
#include <QJsonDocument>
#include <QMainWindow>
#include <QSocketNotifier>
#include <QWebEnginePage>
#include <QWebEnginePermission>
#include <QWebEngineProfile>
#include <QWebEngineScript>
#include <QWebEngineScriptCollection>
#include <QWebEngineSettings>
#include <QWebEngineUrlRequestInterceptor>
#include <QWebEngineUrlRequestJob>
#include <QWebEngineUrlScheme>
#include <QWebEngineUrlSchemeHandler>
#include <QWebEngineView>
#include <QCloseEvent>
#include <cstdio>
#include <unistd.h>

static const char *SCHEME = "chatctrl-call";
static const QString MARK = QStringLiteral("\u0001chatctrl\u0001");

static void out(const QByteArray &line) {
    fwrite(line.constData(), 1, line.size(), stdout);
    fputc('\n', stdout);
    fflush(stdout);
}

class Assets : public QWebEngineUrlSchemeHandler {
public:
    explicit Assets(QString root, QObject *parent) : QWebEngineUrlSchemeHandler(parent), root(std::move(root)) {}
    void requestStarted(QWebEngineUrlRequestJob *job) override {
        QString path = job->requestUrl().path();
        if (path.startsWith('/')) path.remove(0, 1);
        if (!path.startsWith("element-call/") || path.contains("..")) {
            job->fail(QWebEngineUrlRequestJob::UrlNotFound);
            return;
        }
        QByteArray data;
        if (path == "element-call/config.json") {
            // Only defaults: no analytics, crash reporting, rageshake or fallback LiveKit service.
            data = "{}";
        } else {
            QFile f(root + "/" + path.mid(QStringLiteral("element-call/").size()));
            if (!f.open(QIODevice::ReadOnly)) {
                job->fail(QWebEngineUrlRequestJob::UrlNotFound);
                return;
            }
            data = f.readAll();
        }
        auto *buf = new QBuffer(job);
        buf->setData(data);
        job->reply(mime(path), buf);
    }

private:
    static QByteArray mime(const QString &p) {
        const QString e = p.section('.', -1);
        if (e == "html") return "text/html";
        if (e == "js" || e == "mjs") return "text/javascript";
        if (e == "css") return "text/css";
        if (e == "json") return "application/json";
        if (e == "svg") return "image/svg+xml";
        if (e == "png") return "image/png";
        if (e == "webp") return "image/webp";
        if (e == "woff2") return "font/woff2";
        if (e == "woff") return "font/woff";
        if (e == "ttf") return "font/ttf";
        if (e == "wasm") return "application/wasm";
        if (e == "mp3") return "audio/mpeg";
        if (e == "ogg") return "audio/ogg";
        if (e == "wav") return "audio/wav";
        return "application/octet-stream";
    }
    QString root;
};

class Filter : public QWebEngineUrlRequestInterceptor {
public:
    Filter(QStringList allowed, QObject *parent) : QWebEngineUrlRequestInterceptor(parent), allowed(std::move(allowed)) {}
    void interceptRequest(QWebEngineUrlRequestInfo &info) override {
        const QUrl u = info.requestUrl();
        const QString s = u.scheme();
        // WebSocket and WebRTC media (LiveKit and its TURN servers) don't come through here.
        if (s != "http" && s != "https") return;
        const QString host = u.host().toLower();
        for (const QString &d : allowed)
            if (host == d || host.endsWith("." + d)) return;
        info.block(true);
    }

private:
    QStringList allowed;
};

class Page : public QWebEnginePage {
public:
    using QWebEnginePage::QWebEnginePage;

protected:
    void javaScriptConsoleMessage(JavaScriptConsoleMessageLevel, const QString &message, int, const QString &source) override {
        // The bridge script (injected at document creation) logs the page's widget API
        // messages with MARK; its source is the script, not the page URL, so don't filter on it.
        if (message.startsWith(MARK)) out("W " + message.mid(MARK.size()).toUtf8());
        else if (qEnvironmentVariableIsSet("CHATCTRL_CALL_DEBUG")) fprintf(stderr, "[page] %s\n", qPrintable(message.left(300)));
    }
    bool acceptNavigationRequest(const QUrl &url, NavigationType, bool) override {
        return url.scheme() == SCHEME;  // the call page never navigates anywhere else
    }
};

class Window : public QMainWindow {
public:
    using QMainWindow::QMainWindow;

protected:
    void closeEvent(QCloseEvent *e) override {
        out("C");
        e->accept();
        QApplication::quit();
    }
};

int main(int argc, char **argv) {
    // Part of ChatCtrl, not a browser: no Qt window frame, and a dark start.
    qputenv("QT_WAYLAND_DISABLE_WINDOWDECORATION", "1");
    QWebEngineUrlScheme scheme(SCHEME);
    scheme.setSyntax(QWebEngineUrlScheme::Syntax::Host);
    // A secure context, so the page may use the microphone and camera.
    scheme.setFlags(QWebEngineUrlScheme::SecureScheme | QWebEngineUrlScheme::CorsEnabled |
                    QWebEngineUrlScheme::LocalAccessAllowed | QWebEngineUrlScheme::FetchApiAllowed);
    QWebEngineUrlScheme::registerScheme(scheme);

    QApplication app(argc, argv);
    app.setApplicationName("ChatCtrl");
    app.setDesktopFileName("com.vknxworks.ChatCtrl");

    QString url, assets, title = "Call";
    QStringList allowed;
    const QStringList args = app.arguments();
    for (int i = 1; i + 1 < args.size(); i += 2) {
        if (args[i] == "--url") url = args[i + 1];
        else if (args[i] == "--assets") assets = args[i + 1];
        else if (args[i] == "--title") title = args[i + 1];
        else if (args[i] == "--allow") allowed = args[i + 1].toLower().split(',', Qt::SkipEmptyParts);
    }
    if (url.isEmpty() || assets.isEmpty()) {
        fprintf(stderr, "usage: chatctrl-call --url URL --assets DIR [--title T] [--allow d1,d2]\n");
        return 2;
    }

    auto *profile = new QWebEngineProfile(&app);  // off the record: nothing stored
    profile->installUrlSchemeHandler(SCHEME, new Assets(assets, profile));
    profile->setUrlRequestInterceptor(new Filter(allowed, profile));

    QWebEngineScript bridge;
    bridge.setName("chatctrl-bridge");
    bridge.setInjectionPoint(QWebEngineScript::DocumentCreation);
    bridge.setWorldId(QWebEngineScript::MainWorld);
    bridge.setRunsOnSubFrames(false);
    bridge.setSourceCode(QStringLiteral(R"JS(
(function() {
  if (window.__chatCtrlBridge) return; window.__chatCtrlBridge = true;
  var log = console.log.bind(console);
  window.addEventListener('message', function(event) {
    if (event.origin !== location.origin) return;  // only the bundled call page
    var d = event.data; if (!d || typeof d !== 'object') return;
    if ((d.response && d.api == 'toWidget') || (!d.response && d.api == 'fromWidget')) {
      log('\u0001chatctrl\u0001' + JSON.stringify(d));
    }
  });
})();
)JS"));
    profile->scripts()->insert(bridge);

    Window win;
    win.setWindowTitle(title);
    win.setStyleSheet("background: #000000;");
    auto *view = new QWebEngineView(&win);
    auto *page = new Page(profile, view);
    view->setPage(page);
    page->setBackgroundColor(Qt::black);
    page->settings()->setAttribute(QWebEngineSettings::PlaybackRequiresUserGesture, false);
    page->settings()->setAttribute(QWebEngineSettings::ScreenCaptureEnabled, false);
    page->settings()->setAttribute(QWebEngineSettings::JavascriptCanOpenWindows, false);
    // Microphone and camera for the call; nothing else.
    QObject::connect(page, &QWebEnginePage::permissionRequested, [](QWebEnginePermission p) {
        const auto t = p.permissionType();
        if (t == QWebEnginePermission::PermissionType::MediaAudioCapture ||
            t == QWebEnginePermission::PermissionType::MediaVideoCapture ||
            t == QWebEnginePermission::PermissionType::MediaAudioVideoCapture)
            p.grant();
        else
            p.deny();
    });
    win.setCentralWidget(view);

    // Messages from ChatCtrl's widget driver.
    auto *notifier = new QSocketNotifier(STDIN_FILENO, QSocketNotifier::Read, &app);
    auto pending = std::make_shared<QByteArray>();
    QObject::connect(notifier, &QSocketNotifier::activated, [&, pending, notifier]() {
        char buf[65536];
        ssize_t n = read(STDIN_FILENO, buf, sizeof buf);
        if (n <= 0) {  // ChatCtrl went away: end the call screen
            notifier->setEnabled(false);
            win.close();
            return;
        }
        pending->append(buf, n);
        int nl;
        while ((nl = pending->indexOf('\n')) >= 0) {
            QByteArray line = pending->left(nl);
            pending->remove(0, nl + 1);
            if (line.startsWith("T ")) {
                // Passed as a JSON string and parsed in the page, so it can only ever be data.
                QJsonArray a;
                a.append(QString::fromUtf8(line.mid(2)));
                const QString lit = QString::fromUtf8(QJsonDocument(a).toJson(QJsonDocument::Compact));
                page->runJavaScript("window.postMessage(JSON.parse(" + lit + "[0]), location.origin);");
            } else if (line == "Q") {
                win.close();
            }
        }
    });

    if (qEnvironmentVariableIsSet("CHATCTRL_CALL_DEBUG")) {
        QObject::connect(page, &QWebEnginePage::loadFinished, [page](bool ok) {
            fprintf(stderr, "[load] finished ok=%d\n", ok);
            page->runJavaScript("'RTCPeerConnection: ' + typeof RTCPeerConnection + ', getUserMedia: ' + typeof (navigator.mediaDevices && navigator.mediaDevices.getUserMedia) + ', secure: ' + window.isSecureContext + ', text: ' + (document.body ? document.body.innerText.slice(0,120).replace(/\\n/g,' | ') : '')",
                [](const QVariant &v) { fprintf(stderr, "[rtc] %s\n", qPrintable(v.toString())); });
        });
    }
    view->load(QUrl(url));
    win.showMaximized();
    return app.exec();
}
