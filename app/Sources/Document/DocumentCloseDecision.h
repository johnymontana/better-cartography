// Better Cartography — proprietary, see app/LICENSE.
#import <AppKit/AppKit.h>

NS_ASSUME_NONNULL_BEGIN
/// Send NSDocument's documented close decision without an unchecked Swift
/// selector/function-pointer cast. A nil selector requests no notification.
void BCNotifyDocumentCloseDelegate(NSDocument *document, id delegate,
                                  SEL _Nullable selector, void *_Nullable context,
                                  BOOL shouldClose);
NS_ASSUME_NONNULL_END
