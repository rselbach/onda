import AppKit

/// Blood owns the main thread and the AppKit event pump. The host is loaded
/// once and retained until the runner has disposed every window.
typealias Exchange = @convention(c) (
    UnsafePointer<UInt8>?, Int, UnsafeMutablePointer<UInt8>?, Int
) -> UInt64
typealias Run = @convention(c) (UInt64) -> Int32

let bridge: Exchange = { input, count, output, capacity in
    MainActor.assumeIsolated {
        autoreleasepool {
            if count == 0 {
                return AppDelegate.shared.read(output, capacity: capacity)
            }
            guard let input,
                  let args = try? JSONDecoder().decode([String].self, from: Data(bytes: input, count: count)),
                  args.count == 3 else { return 0 }
            AppDelegate.shared.command(args[0], args[1], args[2])
            return 0
        }
    }
}

guard let library = Bundle.main.privateFrameworksURL?.appending(path: "libOndaDesktop.dylib"),
      let handle = dlopen(library.path, RTLD_NOW | RTLD_LOCAL),
      let symbol = dlsym(handle, "onda_run"),
      let trap = dlsym(handle, "blood_last_trap_code") else {
    Log.app.fault("Could not load the Blood desktop")
    exit(2)
}

let result = unsafeBitCast(symbol, to: Run.self)(unsafeBitCast(bridge, to: UInt64.self))
let trapCode = unsafeBitCast(trap, to: (@convention(c) () -> Int32).self)()
MainActor.assumeIsolated { AppDelegate.shared.stop() }
if trapCode != 0 {
    Log.app.fault("Blood desktop stopped with trap \(trapCode)")
    exit(2)
}

exit(result)
