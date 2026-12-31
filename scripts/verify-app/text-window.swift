// Shows the text in the first argument with all of it selected, so Parrot can
// copy it. Prints "ready" once the window is up. On SIGTERM it puts back the
// clipboard it found, because Parrot itself only restores text.
import AppKit

let pasteboard = NSPasteboard.general
let savedItems: [[NSPasteboard.PasteboardType: Data]] = (pasteboard.pasteboardItems ?? []).map {
  item in
  var contents: [NSPasteboard.PasteboardType: Data] = [:]
  for type in item.types { contents[type] = item.data(forType: type) }
  return contents
}

let app = NSApplication.shared
app.setActivationPolicy(.regular)

// Cmd+C only works with a Copy item in the menu bar.
let editMenu = NSMenu(title: "Edit")
editMenu.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
let editItem = NSMenuItem()
editItem.submenu = editMenu
let mainMenu = NSMenu()
mainMenu.addItem(NSMenuItem())
mainMenu.addItem(editItem)
app.mainMenu = mainMenu

let window = NSWindow(
  contentRect: NSRect(x: 200, y: 500, width: 560, height: 200),
  styleMask: [.titled], backing: .buffered, defer: false)
window.title = "Text for Parrot to read"
let textView = NSTextView(frame: window.contentView!.bounds)
textView.string = CommandLine.arguments[1]
window.contentView!.addSubview(textView)
window.makeKeyAndOrderFront(nil)
window.makeFirstResponder(textView)
textView.selectAll(nil)

signal(SIGTERM, SIG_IGN)
let terminate = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .main)
terminate.setEventHandler {
  pasteboard.clearContents()
  pasteboard.writeObjects(
    savedItems.map { contents in
      let item = NSPasteboardItem()
      for (type, data) in contents { item.setData(data, forType: type) }
      return item
    })
  exit(0)
}
terminate.resume()

DispatchQueue.main.async {
  print("ready")
  fflush(stdout)
}
app.run()
