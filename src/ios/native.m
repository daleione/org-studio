@import UIKit;
@import UniformTypeIdentifiers;
#import <objc/runtime.h>

NSData *OrgSymbolPNG(NSString *name, unsigned short size) NS_RETURNS_RETAINED {
    UIImageSymbolConfiguration *config =
        [UIImageSymbolConfiguration configurationWithPointSize:size weight:UIImageSymbolWeightRegular];
    UIImage *symbol =
        [UIImage systemImageNamed:name withConfiguration:config] ?: [UIImage systemImageNamed:@"doc"];
    UIGraphicsImageRendererFormat *format = [UIGraphicsImageRendererFormat defaultFormat];
    format.scale = 1;
    UIGraphicsImageRenderer *renderer = [[UIGraphicsImageRenderer alloc] initWithSize:symbol.size
                                                                               format:format];
    return [renderer PNGDataWithActions:^(UIGraphicsImageRendererContext *__unused context) {
        [symbol drawAtPoint:CGPointZero];
    }];
}

@interface OrgDocumentPicker : NSObject <UIDocumentPickerDelegate>
@property(copy) void (^complete)(NSString *);
@end

@implementation OrgDocumentPicker
- (void)documentPicker:(UIDocumentPickerViewController *)controller
    didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    NSURL *url = urls.firstObject;
    if (!url) {
        self.complete(nil);
        return;
    }
    BOOL scoped = [url startAccessingSecurityScopedResource];
    NSData *bookmark = [url bookmarkDataWithOptions:NSURLBookmarkCreationMinimalBookmark
                     includingResourceValuesForKeys:nil
                                      relativeToURL:nil
                                              error:nil];
    NSMutableDictionary *ref = [@{@"path" : url.path} mutableCopy];
    if (bookmark)
        ref[@"bookmark"] = [bookmark base64EncodedStringWithOptions:0];
    NSData *data = [NSJSONSerialization dataWithJSONObject:ref options:0 error:nil];
    self.complete([[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding]);
    if (scoped)
        [url stopAccessingSecurityScopedResource];
}
- (void)documentPickerWasCancelled:(UIDocumentPickerViewController *)controller {
    self.complete(nil);
}
@end

BOOL OrgPickDocument(void (^complete)(NSString *)) {
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if (scene.activationState != UISceneActivationStateForegroundActive ||
            ![scene isKindOfClass:UIWindowScene.class])
            continue;
        for (UIWindow *window in ((UIWindowScene *)scene).windows) {
            if (!window.isKeyWindow || !window.rootViewController ||
                window.rootViewController.presentedViewController)
                continue;
            NSArray *types = @[
                [UTType typeWithFilenameExtension:@"org"], [UTType typeWithFilenameExtension:@"md"],
                [UTType typeWithFilenameExtension:@"markdown"]
            ];
            UIDocumentPickerViewController *picker =
                [[UIDocumentPickerViewController alloc] initForOpeningContentTypes:types asCopy:NO];
            OrgDocumentPicker *delegate = [[OrgDocumentPicker alloc] init];
            delegate.complete = complete;
            picker.delegate = delegate;
            picker.view.accessibilityIdentifier = @"document-picker";
            // UIKit holds its delegate weakly. The picker owns it until dismissal.
            objc_setAssociatedObject(picker, @selector(documentPickerWasCancelled:), delegate,
                                     OBJC_ASSOCIATION_RETAIN_NONATOMIC);
            [window.rootViewController presentViewController:picker animated:YES completion:nil];
            return YES;
        }
    }
    return NO;
}
