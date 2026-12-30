#import <AppKit/AppKit.h>
#import <Carbon/Carbon.h>
#include <stdbool.h>

// Allow only ASCII-capable input sources in the active text input document, or lift that
// limit again. Browsers use the same call for password fields. macOS switches the input
// source itself. Returns false when the change could not be made yet; the caller retries.
bool pmv_input_source_set_ascii_only(bool on) {
    @autoreleasepool {
        // TSMGetActiveDocument can be out of date until the current context is asked for.
        (void)[NSTextInputContext currentInputContext];
        TSMDocumentID document = TSMGetActiveDocument();
        if (!document) return false;
        if (!on) {
            TSMRemoveDocumentProperty(document, kTSMDocumentEnabledInputSourcesPropertyTag);
            return true;
        }
        CFArrayRef sources = TISCreateASCIICapableInputSourceList();
        if (!sources) return false;
        OSStatus status = TSMSetDocumentProperty(
            document, kTSMDocumentEnabledInputSourcesPropertyTag, sizeof(sources), &sources);
        CFRelease(sources);
        return status == noErr;
    }
}
