#import "bridge.h"

@interface OrgCardLayout : UICollectionViewFlowLayout
@end
@implementation OrgCardLayout
- (NSArray *)layoutAttributesForElementsInRect:(CGRect)rect {
    NSMutableArray *result = [NSMutableArray array];
    for (UICollectionViewLayoutAttributes *original in [super layoutAttributesForElementsInRect:rect]) {
        UICollectionViewLayoutAttributes *a = [original copy];
        a.zIndex = a.indexPath.item;
        if (!UIAccessibilityIsReduceMotionEnabled()) {
            CATransform3D t = CATransform3DIdentity;
            t.m34 = -1.0 / 900;
            a.transform3D = CATransform3DRotate(t, -0.09, 1, 0, 0);
        }
        [result addObject:a];
    }
    return result;
}
- (BOOL)shouldInvalidateLayoutForBoundsChange:(CGRect)bounds {
    return !CGSizeEqualToSize(self.collectionView.bounds.size, bounds.size);
}
@end

@implementation OrgOverview {
    UICollectionView *_list;
    NSArray<NSDictionary *> *_documents;
    NSString *_active;
    NSCache *_frames;
    NSDictionary *_labels;
    OrgEvent _event;
}
- (instancetype)initWithDocuments:(NSArray *)docs
                           active:(NSString *)active
                           frames:(NSCache *)frames
                           labels:(NSDictionary *)labels
                            event:(OrgEvent)event {
    if (!(self = [super initWithFrame:CGRectZero]))
        return nil;
    _active = active;
    _frames = frames;
    _labels = labels;
    _event = [event copy];
    NSMutableArray *order = [docs mutableCopy];
    for (NSDictionary *d in docs)
        if ([d[@"id"] isEqual:active]) {
            [order removeObject:d];
            [order addObject:d];
            break;
        }
    _documents = order;
    OrgCardLayout *layout = [OrgCardLayout new];
    layout.minimumLineSpacing = UIAccessibilityIsReduceMotionEnabled() ? 12 : -130;
    layout.sectionInset = UIEdgeInsetsMake(12, 14, 20, 14);
    _list = [[UICollectionView alloc] initWithFrame:self.bounds collectionViewLayout:layout];
    _list.backgroundColor = UIColor.secondarySystemBackgroundColor;
    _list.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    _list.delegate = self;
    _list.dataSource = self;
    [_list registerClass:UICollectionViewCell.class forCellWithReuseIdentifier:@"document"];
    [self addSubview:_list];
    self.accessibilityIdentifier = @"document-overview";
    return self;
}
- (CGSize)collectionView:(UICollectionView *)v
                    layout:(UICollectionViewLayout *)l
    sizeForItemAtIndexPath:(NSIndexPath *)i {
    return CGSizeMake(MAX(1, MIN(680, v.bounds.size.width - 28)),
                      MIN(350, MAX(190, v.bounds.size.height * .5)));
}
- (UIEdgeInsets)collectionView:(UICollectionView *)v
                        layout:(UICollectionViewLayout *)layout
        insetForSectionAtIndex:(NSInteger)section {
    CGFloat w = MAX(1, MIN(680, v.bounds.size.width - 28)), h = MIN(350, MAX(190, v.bounds.size.height * .5));
    CGFloat total = h + (_documents.count - 1) * (h + ((OrgCardLayout *)layout).minimumLineSpacing);
    CGFloat x = (v.bounds.size.width - w) / 2;
    return UIEdgeInsetsMake(MAX(12, v.bounds.size.height - total - 20), x, 20, x);
}
- (NSInteger)collectionView:(UICollectionView *)v numberOfItemsInSection:(NSInteger)section {
    return _documents.count;
}
- (UICollectionViewCell *)collectionView:(UICollectionView *)v cellForItemAtIndexPath:(NSIndexPath *)index {
    UICollectionViewCell *cell = [v dequeueReusableCellWithReuseIdentifier:@"document" forIndexPath:index];
    UIView *body = cell.contentView;
    for (UIView *sub in body.subviews)
        [sub removeFromSuperview];
    NSDictionary *d = _documents[index.item];
    NSString *key = d[@"id"];
    BOOL active = [key isEqual:_active];
    body.backgroundColor = UIColor.systemBackgroundColor;
    body.layer.cornerRadius = 16;
    body.clipsToBounds = YES;
    cell.layer.shadowColor = UIColor.blackColor.CGColor;
    cell.layer.shadowOpacity = .18;
    cell.layer.shadowRadius = 8;
    OrgEvent send = _event;
    UIButton *title = [UIButton buttonWithType:UIButtonTypeSystem];
    [title setTitle:d[@"name"] forState:UIControlStateNormal];
    [title setTitleColor:UIColor.labelColor forState:UIControlStateNormal];
    title.contentHorizontalAlignment = UIControlContentHorizontalAlignmentLeading;
    title.titleLabel.font = [UIFont preferredFontForTextStyle:UIFontTextStyleHeadline];
    title.titleLabel.adjustsFontForContentSizeCategory = YES;
    title.titleLabel.lineBreakMode = NSLineBreakByTruncatingMiddle;
    title.accessibilityTraits |= active ? UIAccessibilityTraitSelected : 0;
    [title.heightAnchor constraintGreaterThanOrEqualToConstant:44].active = YES;
    [title addAction:[UIAction actionWithHandler:^(UIAction *__unused a) {
               send(@"select", key);
           }]
        forControlEvents:UIControlEventTouchUpInside];
    UILabel *current = [UILabel new];
    current.text = active ? _labels[@"current"] : @"";
    current.textColor = UIColor.secondaryLabelColor;
    current.font = [UIFont preferredFontForTextStyle:UIFontTextStyleCaption1];
    UIButton *close = [UIButton buttonWithType:UIButtonTypeClose];
    close.accessibilityLabel = [NSString stringWithFormat:@"%@ %@", _labels[@"close_file"], d[@"name"]];
    [close addAction:[UIAction actionWithHandler:^(__kindof UIAction *__unused a) {
               send(@"close", key);
           }]
        forControlEvents:UIControlEventTouchUpInside];
    UIStackView *head = [[UIStackView alloc] initWithArrangedSubviews:@[ title, current, close ]];
    head.spacing = 8;
    head.alignment = UIStackViewAlignmentCenter;
    [body addSubview:head];
    head.translatesAutoresizingMaskIntoConstraints = NO;
    UIView *box = [UIView new];
    box.clipsToBounds = YES;
    [body addSubview:box];
    box.translatesAutoresizingMaskIntoConstraints = NO;
    [NSLayoutConstraint activateConstraints:@[
        [head.topAnchor constraintEqualToAnchor:body.topAnchor],
        [head.leadingAnchor constraintEqualToAnchor:body.leadingAnchor constant:12],
        [head.trailingAnchor constraintEqualToAnchor:body.trailingAnchor constant:-4],
        [head.heightAnchor constraintGreaterThanOrEqualToConstant:48],
        [close.widthAnchor constraintEqualToConstant:44], [close.heightAnchor constraintEqualToConstant:44],
        [box.topAnchor constraintEqualToAnchor:head.bottomAnchor],
        [box.bottomAnchor constraintEqualToAnchor:body.bottomAnchor],
        [box.leadingAnchor constraintEqualToAnchor:body.leadingAnchor],
        [box.trailingAnchor constraintEqualToAnchor:body.trailingAnchor]
    ]];
    UIView *frame = [_frames objectForKey:key];
    if (frame) {
        frame.userInteractionEnabled = NO;
        frame.accessibilityElementsHidden = YES;
        frame.frame = CGRectMake(0, 0, body.bounds.size.width, frame.bounds.size.height);
        [box addSubview:frame];
    } else {
        UILabel *summary = [UILabel new];
        summary.font = [UIFont preferredFontForTextStyle:UIFontTextStyleBody];
        summary.numberOfLines = 6;
        summary.text = d[@"excerpt"];
        summary.frame = CGRectInset(box.bounds, 12, 4);
        summary.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
        [box addSubview:summary];
    }
    cell.accessibilityIdentifier = [@"card-" stringByAppendingString:key];
    cell.isAccessibilityElement = NO;
    return cell;
}
- (void)collectionView:(UICollectionView *)v didSelectItemAtIndexPath:(NSIndexPath *)index {
    _event(@"select", _documents[index.item][@"id"]);
}
- (UICollectionViewCell *)cardForDocument:(NSString *)key {
    for (NSIndexPath *index in _list.indexPathsForVisibleItems) {
        if ([_documents[index.item][@"id"] isEqual:key])
            return [_list cellForItemAtIndexPath:index];
    }
    return nil;
}
- (void)revealCurrent {
    if (_documents.count) {
        [_list layoutIfNeeded];
        [_list scrollToItemAtIndexPath:[NSIndexPath indexPathForItem:_documents.count - 1 inSection:0]
                      atScrollPosition:UICollectionViewScrollPositionBottom
                              animated:NO];
    }
}
@end
