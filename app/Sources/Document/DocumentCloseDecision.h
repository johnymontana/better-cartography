// Better Cartography — proprietary, see app/LICENSE.
#import <AppKit/AppKit.h>

NS_ASSUME_NONNULL_BEGIN
/// Keep AppKit's recovery/revert behavior intact while identifying snapshot
/// reads to the native file-provenance adapter. NSDocument invokes init/read on
/// its concurrent opening queue; no Swift actor hop belongs in this boundary.
@interface BCSnapshotAwareDocument : NSDocument
- (instancetype)init NS_DESIGNATED_INITIALIZER NS_SWIFT_NONISOLATED;
@property(nonatomic, readonly) BOOL bc_readingSnapshot NS_SWIFT_NONISOLATED;
/// Invoked after AppKit has installed its opening URL and modification date.
- (void)bc_didInitializeContents NS_SWIFT_NONISOLATED;
@end

/// Send NSDocument's documented close decision without an unchecked Swift
/// selector/function-pointer cast. A nil selector requests no notification.
void BCNotifyDocumentCloseDelegate(NSDocument *document, id delegate,
                                  SEL _Nullable selector, void *_Nullable context,
                                  BOOL shouldClose);
NS_ASSUME_NONNULL_END
