@import UIKit;

typedef void (^OrgEvent)(NSString *command, NSString *value);
void OrgBeginScrollFrames(UIView *canvas);
void OrgEndScrollFrames(UIView *canvas);

@interface OrgOverview : UIView <UICollectionViewDataSource, UICollectionViewDelegateFlowLayout>
- (instancetype)initWithDocuments:(NSArray<NSDictionary *> *)docs
                           active:(NSString *)active
                           frames:(NSCache *)frames
                           labels:(NSDictionary *)labels
                            event:(OrgEvent)event;
- (void)revealCurrent;
- (UICollectionViewCell *)cardForDocument:(NSString *)key;
@end

UIButton *OrgActionButton(NSString *symbol, NSString *label, void (^action)(void));
UIImage *OrgDocumentIcon(NSString *name);
@interface OrgContinueCell : UITableViewCell
- (void)configureWithRecent:(NSDictionary *)recent labels:(NSDictionary *)labels;
@end
@interface OrgAppearance : UIViewController
- (instancetype)initWithLabels:(NSDictionary *)labels event:(OrgEvent)event;
- (void)apply:(NSDictionary *)state;
- (void)presentFrom:(UIViewController *)presenter anchor:(UIBarButtonItem *)anchor;
@end
